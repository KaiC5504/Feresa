// Measures CI from GitHub's own records, and checks that the same tests ran:
//   node tools/ci-bench.mjs times [--branch b] [--workflow ci.yml] [--limit 100] [run id...]
//   node tools/ci-bench.mjs steps <run id...>          each job and step
//   node tools/ci-bench.mjs tests <run id> [run id]    test names of one run, or what differs in two
// Times are seconds. GitHub stamps steps to the second; the Rust split comes from the log.
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";

const REPO = "KaiC5504/Feresa";
const SAVED = path.join(os.tmpdir(), "feresa-ci-bench");
mkdirSync(SAVED, { recursive: true });

const [command, ...rest] = process.argv.slice(2);
const options = {};
const ids = [];
for (let i = 0; i < rest.length; i++) {
  if (rest[i].startsWith("--")) options[rest[i].slice(2)] = rest[++i];
  else ids.push(rest[i]);
}

if (command === "times") times();
else if (command === "steps") for (const id of ids) steps(load(id));
else if (command === "tests") tests();
else {
  console.error("say times, steps or tests");
  process.exit(1);
}

function times() {
  const list = ids.length ? ids : successful();
  const runs = list.map(load);
  for (const kind of ["warm", "cold"]) {
    const some = runs.filter((r) => r.kind === kind);
    if (!some.length) continue;
    console.log(`\n${kind}: ${some.length} runs`);
    const rows = {
      "wall clock": some.map((r) => r.wall),
      "queue, longest": some.map((r) => r.queue),
      "runner startup, longest": some.map((r) => r.startup),
      "runner minutes": some.map((r) => r.minutes),
    };
    const keys = [...new Set(some.flatMap((r) => Object.keys(r.parts)))];
    for (const key of keys) rows[key] = some.map((r) => r.parts[key]).filter((v) => v !== undefined);
    table(rows);
  }
  console.log("\nrun, kind, wall clock, commit");
  for (const r of runs) console.log(`${r.id} ${r.kind} ${r.wall} ${r.sha.slice(0, 7)} ${r.conclusion}`);
}

function table(rows) {
  console.log(`${"".padEnd(46)}${["p50", "p95", "worst", "n"].map((h) => h.padStart(8)).join("")}`);
  for (const [label, values] of Object.entries(rows)) {
    const sorted = [...values].sort((a, b) => a - b);
    const at = (q) => sorted[Math.max(0, Math.ceil(q * sorted.length) - 1)];
    console.log(`${label.slice(0, 45).padEnd(46)}${[at(0.5), at(0.95), sorted.at(-1)].map((v) => v.toFixed(1).padStart(8)).join("")}${String(values.length).padStart(8)}`);
  }
}

function steps(run) {
  console.log(`\n${run.id} ${run.kind}, ${run.wall} s wall clock, ${run.conclusion}`);
  for (const job of run.jobs) {
    console.log(`  +${since(run.created, job.created_at)} queued ${since(job.created_at, job.started_at)}, ran ${since(job.started_at, job.completed_at)}: ${job.name} (${job.conclusion})`);
    const own = Object.entries(run.parts).filter(([k]) => k.startsWith(`${job.name} / `));
    for (const [k, v] of own) if (v) console.log(`      ${String(v).padStart(6)}  ${k.slice(job.name.length + 3)}`);
  }
}

function tests() {
  const [a, b] = ids.map((id) => named(load(id)));
  if (!b) {
    for (const [name, result] of [...a].sort()) console.log(`${result}\t${name}`);
    return count(a);
  }
  count(a);
  count(b);
  const lost = [...a.keys()].filter((name) => !b.has(name));
  const added = [...b.keys()].filter((name) => !a.has(name));
  const changed = [...a.keys()].filter((name) => b.has(name) && b.get(name) !== a.get(name));
  for (const [label, list] of Object.entries({ lost, added, changed })) {
    console.log(`${label}: ${list.length}`);
    for (const name of list) console.log(`  ${name} ${a.get(name) ?? "-"} -> ${b.get(name) ?? "-"}`);
  }
  if (lost.length || changed.length) process.exit(1);
}

function count(names) {
  const by = (kind, result) => [...names].filter(([n, r]) => n.startsWith(kind) && r === result).length;
  console.log(`rust: ${by("rust ", "ok")} passed, ${by("rust ", "ignored")} ignored; interface files: ${by("web ", "ok")} passed`);
}

/** `rust <program> <test>` and `web <file>`, each with its result. */
function named(run) {
  const names = new Map();
  for (const job of run.jobs) {
    let program = "";
    for (const { text } of logOf(run, job)) {
      const started = /Running (?:unittests )?(\S+) \(.*?feresa-(\w[\w-]*?)[\\/][0-9a-f]{16}/.exec(text);
      const grouped = /##\[group\](?:FAILED )?feresa-(\S+) (\w+) (\S+)(?: \(.*\))?: \d+ passed/.exec(text);
      if (started) program = `feresa-${started[2]} ${path.win32.basename(started[1], ".rs")}`;
      if (grouped) program = `feresa-${grouped[1]} ${grouped[2] === "test" ? grouped[3] : grouped[2] === "lib" ? "lib" : grouped[3] === `feresa-${grouped[1]}` || grouped[1] === "desktop" ? "main" : grouped[3]}`;
      // A test's own output can land between its name and its result.
      const test = /^test (\S+) \.\.\. (?:.*?)(ok|FAILED|ignored)\b/.exec(text) ?? /^test (\S+) \.\.\./.exec(text);
      if (test) names.set(`rust ${program} ${test[1]}`, test[2] ?? "ok");
      const file = /^\s*(✓|❯|×)\s+(?:\|?unit\|?\s+)?(src\/\S+\.test\.tsx?) \(/.exec(text);
      if (file) names.set(`web ${file[2]}`, file[1] === "✓" ? "ok" : "FAILED");
    }
  }
  return names;
}

function successful() {
  const args = ["run", "list", "-R", REPO, "--workflow", options.workflow ?? "ci.yml", "--status", "success", "--limit", options.limit ?? "100", "--json", "databaseId"];
  if (options.branch) args.push("--branch", options.branch);
  return JSON.parse(gh(...args)).map((r) => String(r.databaseId));
}

function load(id) {
  const file = path.join(SAVED, `${id}.json`);
  if (!existsSync(file)) {
    const run = JSON.parse(gh("api", `repos/${REPO}/actions/runs/${id}`));
    const { jobs } = JSON.parse(gh("api", `repos/${REPO}/actions/runs/${id}/jobs?per_page=100`));
    if (run.status !== "completed") throw new Error(`run ${id} is ${run.status}`);
    writeFileSync(file, JSON.stringify({ run, jobs }));
  }
  const { run, jobs } = JSON.parse(readFileSync(file, "utf8"));
  const created = run.run_started_at;
  const ran = jobs.filter((j) => j.conclusion !== "skipped");
  const result = {
    id,
    jobs: ran,
    created,
    sha: run.head_sha,
    conclusion: run.conclusion,
    wall: since(created, ran.map((j) => j.completed_at).sort().at(-1)),
    queue: Math.max(...ran.map((j) => since(j.created_at, j.started_at))),
    startup: Math.max(...ran.map((j) => since(j.started_at, j.steps[0]?.completed_at ?? j.started_at))),
    minutes: ran.reduce((n, j) => n + since(j.started_at, j.completed_at), 0) / 60,
    parts: {},
  };
  let restored = 0;
  let missed = 0;
  for (const job of ran) {
    for (const step of job.steps) {
      const label = `${job.name} / ${step.name.replace(/@[0-9a-f]{40}/, "")}`;
      result.parts[label] = (result.parts[label] ?? 0) + since(step.started_at, step.completed_at);
    }
    const log = logOf(result, job);
    for (const { text } of log) {
      // npm's download cache does not count: a run is cold when nothing was built before it.
      if (/^Cache restored from key: (?!node-cache)|^Restored from cache key/.test(text)) restored++;
      if (/^(Cache not found for input keys|No cache found)/.test(text)) missed++;
      const received = /^Received (\d+) of \1 \(100/.exec(text);
      if (received) add(result.parts, `${job.name} / cache MB`, Math.round(received[1] / 1e6));
    }
    rustParts(result.parts, job.name, log);
  }
  result.kind = missed > 0 || restored === 0 ? "cold" : "warm";
  return result;
}

/** Compile, link and run times inside the Rust steps. */
function rustParts(parts, job, log) {
  let open;
  for (const { at, text } of log) {
    const own = /^rust-tests: \S+ (built|ran) .*?in ([\d.]+)s/.exec(text);
    if (own) parts[`${job} / Rust tests: ${own[1] === "built" ? "compile and link" : "run"}`] = Number(own[2]);
    const program = /^##\[group\](?:FAILED )?(feresa-.*): \d+ passed in ([\d.]+)s/.exec(text);
    if (program) parts[`${job} / run ${program[1]}`] = Number(program[2]);
    const finished = /Finished .(test|dev). profile .* in (?:(\d+)m )?([\d.]+)s/.exec(text);
    if (finished && !own) parts[`${job} / cargo ${finished[1]} build`] = Number(finished[2] ?? 0) * 60 + Number(finished[3]);
    const running = /Running (?:unittests )?(\S+) \(.*?feresa-(\w[\w-]*?)[\\/][0-9a-f]{16}/.exec(text) ?? /Doc-tests feresa_(\w+)/.exec(text);
    if (running || /^Post job|##\[error\]/.test(text)) {
      if (open) parts[`${job} / run ${open.name}`] = (at - open.at) / 1000;
      open = running && { at, name: running[2] ? `feresa-${running[2]} ${path.win32.basename(running[1])}` : `feresa-${running[1]} doctests` };
    }
  }
}

function logOf(run, job) {
  const file = path.join(SAVED, `${job.id}.log`);
  // GitHub stores a log some seconds after its job ends.
  for (let tries = 1; !existsSync(file); tries++) {
    try {
      writeFileSync(file, gh("api", "--allow-escape-sequences", `repos/${REPO}/actions/jobs/${job.id}/logs`));
    } catch (error) {
      if (tries === 10) throw error;
      Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 3000);
    }
  }
  return readFileSync(file, "utf8")
    .split("\n")
    .map((line) => ({ at: new Date(line.slice(0, 28).trim()), text: line.slice(29).replace(/\x1b\[[0-9;]*m/g, "").trimEnd() }));
}

function add(parts, key, value) {
  parts[key] = (parts[key] ?? 0) + value;
}

function since(from, to) {
  return Math.max(0, (new Date(to) - new Date(from)) / 1000);
}

function gh(...args) {
  return execFileSync("gh", args, { encoding: "utf8", maxBuffer: 1 << 30 });
}
