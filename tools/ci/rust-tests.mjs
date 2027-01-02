// Builds and runs one share of the workspace's Rust tests: node tools/ci/rust-tests.mjs <shard>
// `<shard> --repeat` runs only the tests named in $REPEAT, over and over beside the shard's others, and
// `changed <commit>` prints the jobs that do so for the tests new or edited since that commit.
// `<shard> --busy` keeps half of the machine's cores busy beside them.
// Every test target belongs to exactly one shard, and one no shard names falls to its package's
// `*` shard or to `*`, so a new test file or crate can't be left out.
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { closeSync, mkdtempSync, openSync, readFileSync, rmSync, statSync } from "node:fs";
import { constants, getPriority, setPriority, tmpdir } from "node:os";
import path from "node:path";
import { makeBusy } from "./busy.mjs";
import { cargo } from "./cargo.mjs";
import { changedTests } from "./changed-tests.mjs";

// `threads` is for tests that mostly wait: more of them at once than the runner has cores. The
// tests that write databases wait on one disk, so their programs are spread over the shards.
// Shards with the same claims share its tests out, each taking the `part` it names.
// The tests run below normal priority, as what a chat starts does: beside tests at normal that gets no
// CPU until they end. `normal` is for terminals, which are at normal in the app too: below it, on a
// busy machine, PowerShell writes ten lines a second into one.
// `optimised` are the packages some tests mostly compute in; overflow checks and debug assertions stay on.
const SHARDS = {
  window: { claims: ["feresa-shell:*"], threads: 8 },
  github: { claims: ["feresa-core:github", "feresa-core:phone", "feresa-core:finish", "feresa-core:skills"], fakeClaude: true, threads: 8 },
  chats: { claims: ["threads", "work_through", "works_in", "rewind", "device_files"].map((it) => `feresa-core:${it}`), fakeClaude: true, threads: 8 },
  // `outside` starts Git all the time, which the window tests in `core` are too slow beside.
  "terminals-1": { claims: ["feresa-core:terminals", "feresa-core:outside"], part: "1/2", threads: 8, normal: true },
  "terminals-2": { claims: ["feresa-core:terminals", "feresa-core:outside"], part: "2/2", threads: 8, normal: true },
  server: { claims: ["feresa-core:server", "feresa-core:mcp", "feresa-core:drafts", "feresa-core:order", "feresa-core:save_point", "feresa-core:runs"], threads: 8 },
  reattach: { claims: ["feresa-core:reattach", "feresa-core:backups", "feresa-core:changes", "feresa-core:made"], fakeClaude: true, threads: 8 },
  moves: { claims: ["feresa-core:moves", "feresa-core:locked", "feresa-core:carry_rest", "feresa-core:kept_rules"], fakeClaude: true, threads: 8 },
  "carry-1": { claims: ["feresa-core:carry_work"], part: "1/3", threads: 8 },
  "carry-2": { claims: ["feresa-core:carry_work"], part: "2/3", threads: 8 },
  "carry-3": { claims: ["feresa-core:carry_work"], part: "3/3", threads: 8 },
  // Kept out of `core`, which has the core's own tests and is the longest without them.
  landing: { claims: ["landing", "trips", "chats", "devices", "device_parts", "device_screen", "device_window", "instructions", "local_issues", "updates"].map((it) => `feresa-core:${it}`), threads: 8 },
  core: { claims: ["feresa-core:*"], threads: 8 },
  crates: { claims: ["*"], threads: 8, optimised: ["feresa-agents", "memchr", "serde_core", "serde_json"] },
};
// The longest programs start first, or one of them runs on alone at the end.
const SLOW = ["feresa-helper:server", "feresa-agents:claude_driver", "feresa-helper:engine", "feresa-agents:process"];
// Fills every core by itself, and others have time limits, so it runs after them.
const ALONE = ["feresa-agents:replay"];
// Tests that wait for one another, as there is one screen. Among the program's others they would hold
// every thread while one of them runs, so they run beside those, as a program of their own, at
// normal priority, as Windows and the programs on the screen do.
const APART = { "feresa-core:feresa_core": "programs::" };
// With `--repeat`, a second program with such tests would take the screen from the repeated ones.
const ON_SCREEN = { ...APART, "feresa-shell:feresa_shell": "app_window::" };
// Twice what the slowest program needs. A test that hangs would otherwise use up the job's own
// limit, which ends it without the output that names the test.
const LIMIT_MS = 5 * 60_000;
// How far into this script CI's own limit of 10 minutes is close.
const JOB_MS = 8.5 * 60_000;
// With `--repeat`: how often, unless the time is up first, which keeps CI fast.
const ROUNDS = 20;
const REPEAT_MS = 2 * 60_000;
// Most of a test's time is spent waiting for the programs it starts, so whole test programs side by
// side keep the runner's four cores busy.
const PROGRAMS = Number(process.env.RUST_TEST_PROGRAMS ?? 4);
// The program of feresa-agents some core tests start. Cargo builds a package's programs only for
// its own integration tests, so a shard that needs it also builds this small one.
const FAKE_CLAUDE = { pkg: "feresa-agents", bin: "feresa-fake-claude", via: "fake_claude_draft" };

const [name, ...flags] = process.argv.slice(2);
const shard = SHARDS[name];
if (!shard && name !== "changed") fail(`no shard "${name}"; there are ${Object.keys(SHARDS).join(", ")}`);
const buildOnly = flags.includes("--build-only");
const shuffle = flags.includes("--shuffle");
// By program: { "feresa-core:threads": ["a_test"] }
const repeated = flags.includes("--repeat") ? JSON.parse(process.env.REPEAT) : null;

const started = Date.now();
// setup.mjs asks cargo ahead of time, while the cache is still on its way.
const asked = path.join(process.env.RUNNER_TEMP ?? "", "cargo-metadata.json");
const packages = JSON.parse(
  process.env.CI_BUILD_DIGEST
    ? readFileSync(asked, "utf8")
    : execFileSync("cargo", ["metadata", "--no-deps", "--locked", "--format-version", "1"], { maxBuffer: 1 << 28 }),
).packages;
const targets = packages.flatMap((pkg) =>
  pkg.targets
    .filter((t) => t.test || t.doctest)
    .map((t) => ({ pkg: pkg.name, name: t.name, kind: kindOf(t), test: t.test, doctest: t.doctest, needs: t["required-features"] ?? [], src: t.src_path, root: path.dirname(pkg.manifest_path) })),
);
checkWorkflow();
if (name === "changed") {
  console.log(JSON.stringify(repeatJobs(changedTests(flags[0]))));
  process.exit(0);
}
const late = (t) => (SLOW.indexOf(`${t.pkg}:${t.name}`) + SLOW.length + 1) % (SLOW.length + 1);
const mine = targets.filter((t) => ownersOf(t).includes(name)).sort((a, b) => late(a) - late(b));
if (!mine.length) fail(`shard ${name} has no tests`);

const built = await build(buildArgs());
const tests = mine.filter((t) => t.test).flatMap((t) => {
  const exe = built.find((b) => b.test && b.pkg === t.pkg && b.kind === t.kind && b.name === t.name);
  if (exe) return [{ ...t, ...exe }];
  const what = `${t.pkg} ${t.kind} ${t.name}`;
  // Cargo leaves out, without a word, what requires a feature that is off. A program's author asked
  // for that; a test file would never run anywhere.
  if (!t.needs.length || t.kind === "test") {
    fail(`cargo built nothing for ${what}${t.needs.length ? `, which requires ${t.needs.join(", ")}` : ""}`);
  }
  console.log(`rust-tests: ${what} is left out, it requires ${t.needs.join(", ")}`);
  return [];
});
console.log(`rust-tests: ${name} built ${tests.length} test programs in ${seconds(started)}`);

const documented = new Set(mine.filter((t) => t.doctest).map((t) => t.pkg));
const logFolder = mkdtempSync(path.join(tmpdir(), "rust-tests-"));
const env = { ...process.env, CARGO: process.env.CARGO ?? "cargo" };
// As `cargo test` tells them, or a Cargo they run in a temp folder is the PC's default one. CI has
// only the right one.
if (!process.env.CI_BUILD_DIGEST) {
  env.RUSTUP_TOOLCHAIN ??= execFileSync("rustup", ["show", "active-toolchain"], { encoding: "utf8" }).split(" ")[0];
}
if (buildOnly) {
  // Cargo can't build doctests without running them, and builds some dependencies again for them.
  // Those must be in the cache too: trim.mjs leaves no code to build them from later.
  const ok = !documented.size || (await runDoctests()).ok;
  rmSync(logFolder, { recursive: true, force: true });
  process.exit(ok ? 0 : 1);
}
if (shard.fakeClaude) {
  env.FERESA_TEST_FAKE_CLAUDE = built.find((b) => !b.test && b.name === FAKE_CLAUDE.bin).exe;
}
if (shard.threads) env.RUST_TEST_THREADS = String(shard.threads);
// GitHub starts a job's steps below normal priority, which the tests at normal would take over.
const given = getPriority();
setPriority(constants.priority.PRIORITY_NORMAL);
console.log(`rust-tests: priority ${given}, now ${getPriority()}`);
// The first start of a new program can take many seconds on a runner, longer than some tests wait.
if (shard.fakeClaude) execFileSync(env.FERESA_TEST_FAKE_CLAUDE, ["--version"]);
if (flags.includes("--busy")) makeBusy(shard.normal ? constants.priority.PRIORITY_NORMAL : constants.priority.PRIORITY_BELOW_NORMAL);
const running = Date.now();
const results = repeated ? await repeat() : await runAll(tests, documented.size ? [runDoctests] : []);
try {
  rmSync(logFolder, { recursive: true, force: true });
} catch {
  // A program a test left behind can still hold its log open.
}
const failed = results.filter((r) => !r.ok);
console.log(`rust-tests: ${name} ran in ${seconds(running)}, ${sum("passed")} passed, ${sum("failed")} failed, ${sum("ignored")} ignored`);
if (failed.length) fail(`failed: ${failed.map((r) => r.label).join(", ")}`);

async function runAll(tests, others = []) {
  const alone = (t) => ALONE.includes(`${t.pkg}:${t.name}`);
  const jobs = [...tests.filter((t) => !alone(t)).flatMap(runsOf), ...others];
  const results = await pool(jobs, PROGRAMS);
  for (const t of tests.filter(alone)) results.push(await runTest(t));
  return results;
}

function runsOf(test) {
  const apart = APART[programOf(test)];
  if (!apart) return [() => runTest(test)];
  const own = async () => {
    const result = await runTest(test, { which: [apart], yields: false });
    if (result.ok && !result.passed) fail(`${programOf(test)} has no ${apart} to run apart`);
    return result;
  };
  return [own, () => runTest(test, { which: ["--skip", apart] })];
}

async function repeat() {
  const wanted = tests.filter((t) => repeated[programOf(t)] && namedIn(t).length);
  // Such as a test only for another system.
  for (const [program, names] of Object.entries(repeated)) {
    if (!wanted.some((t) => programOf(t) === program)) console.log(`${program} is built without ${names.join(", ")}`);
  }
  const alone = (t) => ALONE.includes(programOf(t));
  const groups = [wanted.filter((t) => !alone(t)), wanted.filter(alone)].filter((group) => group.length);
  const results = [];
  for (const group of groups) {
    const crowd = group.some(alone) ? null : keepCrowded();
    results.push(...(await repeatTests(group, REPEAT_MS / groups.length)));
    crowd?.end();
  }
  return results;
}

async function repeatTests(wanted, within) {
  const from = Date.now();
  const results = [];
  let [rounds, bad, longest] = [0, 0, 0];
  // After a long build there may be no time for another round before CI's own limit.
  const time = () => Math.min(from + within, started + JOB_MS - 2 * longest) - Date.now();
  while (!rounds || (rounds < ROUNDS && bad < 3 && time() > 0)) {
    const begun = Date.now();
    const round = await pool(wanted.flatMap(repeatsOf), PROGRAMS);
    longest = Math.max(longest, Date.now() - begun);
    rounds++;
    if (round.some((r) => !r.ok)) bad++;
    results.push(...round);
  }
  console.log(`${bad ? "::error::" : ""}the new and edited tests of ${wanted.map(programOf).join(", ")} failed in ${bad} of ${rounds} rounds`);
  return results;
}

/** Runs of the tests to repeat in one program, each at the priority it has in the shard's own job. */
function repeatsOf(test) {
  const isApart = (name) => APART[programOf(test)] && name.startsWith(APART[programOf(test)]);
  const names = namedIn(test);
  const run = (which, label, yields) => (which.length ? [() => runTest(test, { which: ["--exact", ...which], label, yields })] : []);
  return [...run(names.filter(isApart), "repeated apart", false), ...run(names.filter((it) => !isApart(it)), "repeated", true)];
}

/**
 * Runs the shard's other tests over and over beside the repeated ones, as many programs as in the
 * shard's own job and never two of the same. Whether they pass is for that job to tell.
 */
function keepCrowded() {
  const others = tests.filter((t) => !ALONE.includes(programOf(t))).flatMap((test) => {
    const names = repeated[programOf(test)] ? namedIn(test) : [];
    const skipped = [...names, ON_SCREEN[programOf(test)]].filter(Boolean);
    const left = (shard.part ? partOf(test) : listed(test)).filter((it) => !skipped.some((name) => it.startsWith(name)));
    if (!left.length) return [];
    // The names of all would be too long for a command line.
    return [{ test, which: shard.part ? ["--exact", ...left] : skipped.flatMap((name) => ["--skip", name]) }];
  });
  const children = new Set();
  let ended = false;
  const start = () => {
    const next = others.shift();
    const child = spawn(next.test.exe, next.which, { cwd: next.test.dir, env: envOf(next.test), stdio: "ignore" });
    giveWay(child);
    children.add(child);
    child.on("exit", () => {
      children.delete(child);
      others.push(next);
      if (!ended) start();
    });
  };
  for (let i = Math.min(others.length, PROGRAMS - 1); i > 0; i--) start();
  const end = () => {
    ended = true;
    children.forEach(endTree);
  };
  // Also when this script gives up in between.
  process.on("exit", end);
  return { end };
}

/** Which shards repeat which tests, as the matrix of a job. */
function repeatJobs(changed) {
  const jobs = {};
  for (const { file, name } of changed) {
    const target = targetOf(path.resolve(file));
    if (!target) fail(`no test program has ${name} of ${file}`);
    // Shards that share a program's tests out have all built the whole program.
    const tests = (jobs[ownersOf(target)[0]] ??= {});
    (tests[programOf(target)] ??= []).push(name);
  }
  return Object.entries(jobs).map(([shard, tests]) => ({ shard, tests: JSON.stringify(tests) }));
}

/** The program a source file is part of: its own, the test folder's it is in, or its package's. */
function targetOf(file) {
  const within = (dir) => file.startsWith(dir + path.sep);
  const own = targets.filter((t) => t.test && within(t.root));
  return (
    own.find((t) => path.normalize(t.src) === file) ??
    own.find((t) => t.kind === "test" && path.basename(t.src) === "main.rs" && within(path.dirname(t.src))) ??
    own.find((t) => ["lib", "bin"].includes(t.kind) && within(path.join(t.root, "src")))
  );
}

function programOf(target) {
  return `${target.pkg}:${target.name}`;
}

function kindOf(target) {
  return ["bin", "test", "example", "bench"].find((k) => target.kind.includes(k)) ?? "lib";
}

function ownersOf(target) {
  for (const claim of [`${target.pkg}:${target.kind === "test" ? target.name : "*"}`, `${target.pkg}:*`, "*"]) {
    const owners = Object.keys(SHARDS).filter((s) => SHARDS[s].claims.includes(claim));
    if (!owners.length) continue;
    const parts = owners.map((s) => SHARDS[s].part ?? "1/1").sort();
    const whole = owners.map((_, i) => `${i + 1}/${owners.length}`);
    if (parts.join() !== whole.join()) fail(`${owners.join(", ")} do not add up to all of ${claim}`);
    return owners;
  }
  return fail(`no shard takes ${target.pkg} ${target.name}`);
}

/** A shard missing from the workflow, or a claimed test that was renamed, would go unrun. One
 *  without a cache would be built from nothing each time. */
function checkWorkflow() {
  const read = (file) => readFileSync(new URL(`../../.github/workflows/${file}`, import.meta.url), "utf8");
  const listed = (text, key) => new RegExp(`${key}: \\[(.*)\\]`).exec(text)?.[1].split(",").map((s) => s.trim()) ?? [];
  const cached = listed(read("ci-cache.yml"), "part");
  for (const file of ["ci.yml", "nightly.yml"]) {
    const workflow = read(file);
    const missing = Object.keys(SHARDS).filter((s) => !listed(workflow, "rust-shards").includes(s));
    if (missing.length) fail(`${file} does not run ${missing.join(", ")}`);
    const shared = Object.fromEntries([...workflow.matchAll(/rust-shards: ([\w-]+), cache: ([\w-]+)/g)].map((it) => it.slice(1)));
    for (const s of Object.keys(SHARDS)) {
      const from = shared[s] ?? s;
      if (!cached.includes(`rust-${from}`)) fail(`${file} takes a cache for ${s} that ci-cache.yml does not make`);
      if (SHARDS[from].claims.join() !== SHARDS[s].claims.join()) fail(`${s} does not build what ${from} does, whose cache it takes`);
    }
  }
  for (const claim of Object.values(SHARDS).flatMap((s) => s.claims)) {
    const [pkg, target] = claim.split(":");
    if (claim !== "*" && !targets.some((t) => t.pkg === pkg && (target === "*" || t.name === target))) {
      fail(`a shard names ${claim}, which does not exist`);
    }
  }
}

/** One command for the whole shard: packages built apart can need their dependencies twice. */
function buildArgs() {
  const names = [...new Set(mine.map((t) => t.pkg))];
  const whole = targets.every((t) => !names.includes(t.pkg) || mine.includes(t));
  const flags = mine.filter((t) => t.test).map((t) => {
    if (t.kind === "lib") return "--lib";
    // Asked for by name, a program whose features are off is an error.
    return t.needs.length && t.kind !== "test" ? `--${t.kind}s` : `--${t.kind}=${t.name}`;
  });
  if (shard.fakeClaude) {
    names.push(FAKE_CLAUDE.pkg);
    flags.push(`--test=${FAKE_CLAUDE.via}`);
  }
  return [...names.flatMap((n) => ["-p", n]), ...(whole && !shard.fakeClaude ? [] : new Set(flags))];
}

async function build(args) {
  const all = ["test", "--locked", "--no-run", "--message-format=json-render-diagnostics", ...config(), ...args];
  console.log(`cargo ${all.join(" ")}`);
  const { code, out } = await cargo(all, { quiet: true });
  if (code !== 0) fail("the Rust tests did not build");
  return out
    .split("\n")
    .filter((line) => line.startsWith('{"reason":"compiler-artifact"'))
    .map((line) => JSON.parse(line))
    .filter((a) => a.executable)
    .map((a) => ({
      pkg: packages.find((p) => p.manifest_path === a.manifest_path)?.name,
      dir: path.dirname(a.manifest_path),
      kind: kindOf(a.target),
      name: a.target.name,
      test: a.profile.test,
      exe: a.executable,
    }));
}

function config() {
  return (shard.optimised ?? []).flatMap((p) => ["--config", `profile.dev.package.${p}.opt-level=1`]);
}

function runTest(test, { which = [], label = which.join(" "), yields = true } = {}) {
  const args = ["-Z", "unstable-options", "--format=json", "--report-time", ...which];
  if (shuffle) args.push("--shuffle");
  if (shard.part && !which.length) args.push("--exact", ...partOf(test));
  const share = label ? ` (${label})` : "";
  return run(`${test.pkg} ${test.kind} ${test.name}${share}`, test.exe, args, test.dir, envOf(test), { yields });
}

function envOf(test) {
  const pkg = packages.find((p) => p.name === test.pkg);
  return {
    ...env,
    // For the unstable options of `runTest`.
    RUSTC_BOOTSTRAP: "1",
    CARGO_MANIFEST_DIR: test.dir,
    CARGO_MANIFEST_PATH: pkg.manifest_path,
    CARGO_PKG_NAME: pkg.name,
    CARGO_PKG_VERSION: pkg.version,
  };
}

/** This shard's share of the tests one program lists. */
function partOf(test) {
  const [part, parts] = shard.part.split("/").map(Number);
  const share = listed(test).filter((_, i) => i % parts === part - 1);
  if (!share.length) fail(`${test.name} has nothing for part ${shard.part}`);
  return share;
}

/** The tests to repeat, by the full names the program gives them. */
function namedIn(test) {
  const names = repeated[programOf(test)];
  return listed(test).filter((it) => names.includes(it.split("::").at(-1)));
}

function listed(test) {
  const out = execFileSync(test.exe, ["--list", "--format=terse"], { cwd: test.dir, encoding: "utf8" });
  return [...out.matchAll(/^(.+): test$/gm)].map((m) => m[1]).sort();
}

/** Names every package of the shard, as the build does: with fewer, cargo builds most dependencies again. */
function runDoctests() {
  const names = [...new Set(mine.map((t) => t.pkg))];
  return run(`${[...documented].join(", ")} doctests`, "cargo", ["test", "--locked", "--doc", ...config(), ...names.flatMap((n) => ["-p", n])], process.cwd(), env, { summaries: documented.size });
}

/** Output goes to files: a pipe stays open for as long as any program a test left behind. */
function run(label, exe, args, cwd, childEnv, { summaries = 1, yields = true } = {}) {
  const from = Date.now();
  // Apart, or what the programs of a test say would come in the middle of a line about another.
  const logs = ["out", "err"].map((it) => path.join(logFolder, `${label.replace(/\W+/g, "-")}.${it}.txt`));
  const files = logs.map((it) => openSync(it, "w"));
  const child = spawn(exe, args, { cwd, env: childEnv, stdio: ["ignore", ...files] });
  files.forEach(closeSync);
  if (yields) giveWay(child);
  return new Promise((resolve) => {
    let sizes = null;
    const limit = setTimeout(() => {
      // A test whose programs are ended before it fails for that.
      sizes = logs.map((it) => statSync(it).size);
      endTree(child);
    }, process.env.CI ? Math.max(0, Math.min(LIMIT_MS, started + JOB_MS - Date.now())) : LIMIT_MS);
    const done = (code) => {
      clearTimeout(limit);
      const [said, errors] = logs.map((it, i) => readFileSync(it).subarray(0, sizes?.[i]).toString().trimEnd());
      const { text, running } = readable(said);
      const totals = [...text.matchAll(/^test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored/gm)];
      const count = (i) => totals.reduce((n, t) => n + Number(t[i]), 0);
      // Without its summary a program has not run all its tests, whatever its exit code.
      const ok = code === 0 && totals.length >= summaries;
      const result = { label, ok, passed: count(1), failed: count(2), ignored: count(3) };
      console.log(`::group::${ok ? "" : "FAILED "}${label}: ${result.passed} passed in ${seconds(from)}`);
      if (errors) console.log(errors);
      console.log(text);
      console.log("::endgroup::");
      if (sizes) console.log(`::error::${label} was stopped after ${seconds(from)}, still running: ${running.join(", ") || "unknown"}`);
      else if (!ok) console.log(`::error::${label} failed (exit ${code})${running.length ? `, in the middle of ${running.join(", ")}` : ""}`);
      resolve(result);
    };
    child.on("error", done);
    child.on("exit", done);
  });
}

/**
 * What libtest says as JSON, in its usual words. Only as JSON does it tell which tests have begun,
 * and why one failed before all have ended. Other lines, such as cargo's, stay as they are.
 */
function readable(said) {
  const lines = [];
  const reasons = [];
  const running = new Set();
  const took = (it) => (it.exec_time >= 1 ? `, ${it.exec_time.toFixed(1)}s` : "");
  for (const line of said.split(/\r?\n/)) {
    // What a test's program said last can stand before it, without an end of line.
    const at = line.indexOf('{ "type": "');
    const it = at < 0 ? null : eventOf(line.slice(at));
    if (!it) {
      lines.push(line);
      continue;
    }
    if (at) lines.push(line.slice(0, at));
    if (it.type === "suite" && it.event !== "started") {
      lines.push(`test result: ${it.event}. ${it.passed} passed; ${it.failed} failed; ${it.ignored} ignored${took(it)}`);
    } else if (it.type === "test" && it.event === "started") running.add(it.name);
    else if (it.type === "test" && it.event !== "timeout") {
      running.delete(it.name);
      // The nightly run looks for a line that ends in FAILED.
      lines.push(`test ${it.name} ... ${it.event === "failed" ? "FAILED" : it.event + took(it)}`);
      if (it.event === "failed") reasons.push(`---- ${it.name}${took(it)} ----\n${[it.stdout, it.message].filter(Boolean).join("\n")}`);
    }
  }
  return { text: [...reasons, ...lines].join("\n"), running: [...running] };
}

function eventOf(text) {
  try {
    return JSON.parse(text);
  } catch {
    return null;
  }
}

function giveWay(child) {
  if (child.pid && !shard.normal) setPriority(child.pid, constants.priority.PRIORITY_BELOW_NORMAL);
}

/** With the programs its tests started, which would keep the runner busy. */
function endTree(child) {
  if (process.platform !== "win32") return child.kill("SIGKILL");
  spawnSync("taskkill", ["/T", "/F", "/PID", String(child.pid)], { stdio: "ignore" });
}

async function pool(tasks, size) {
  const results = [];
  let next = 0;
  const worker = async () => {
    while (next < tasks.length) results.push(await tasks[next++]());
  };
  await Promise.all(Array.from({ length: size }, worker));
  return results;
}

function sum(key) {
  return results.reduce((n, r) => n + r[key], 0);
}

function seconds(from) {
  return `${((Date.now() - from) / 1000).toFixed(1)}s`;
}

function fail(message) {
  console.error(`rust-tests: ${message}`);
  process.exit(1);
}
