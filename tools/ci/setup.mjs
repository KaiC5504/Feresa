// Readies a hosted Windows runner for one CI job, and names that job's cache:
//   node tools/ci/setup.mjs rust <shard> | lint | web
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { appendFileSync, existsSync, mkdirSync, readFileSync, readdirSync } from "node:fs";
import path from "node:path";

const [job, shard] = process.argv.slice(2);
const temp = process.env.RUNNER_TEMP;
const env = {};
const paths = [];
const outputs = {};

// The runner's C: drive writes small files several times slower than the drive the checkout is
// on, and the tests make thousands of them.
env.TEMP = env.TMP = path.join(temp, "t");
mkdirSync(env.TEMP, { recursive: true });

if (job === "web") {
  const wanted = "24";
  const installed = "C:\\hostedtoolcache\\windows\\node";
  const version = existsSync(installed) && readdirSync(installed).filter((v) => v.startsWith(`${wanted}.`)).sort(newest)[0];
  if (version) paths.push(path.join(installed, version, "x64"));
  else outputs["install-node"] = wanted;
  const lock = blobs("apps/desktop/package.json", "apps/desktop/package-lock.json");
  name("web", [version || wanted, scripts()], lock);
} else {
  env.CARGO_HOME = path.join(temp, "cargo");
  Object.assign(env, {
    CARGO_TERM_COLOR: "always",
    // No debug info: panics keep file and line without it, and it is most of what gets linked.
    CARGO_PROFILE_DEV_DEBUG: "0",
    CARGO_PROFILE_DEV_STRIP: "debuginfo",
    CARGO_INCREMENTAL: process.env.CI_INCREMENTAL ?? "1",
    CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER: "rust-lld",
  });
  // Git's launcher in `bin` starts a second program for every command; this is the git it starts.
  const git = "C:\\Program Files\\Git\\ucrt64\\bin";
  if (existsSync(path.join(git, "git.exe"))) paths.push(git);

  const channel = /channel\s*=\s*"([^"]+)"/.exec(readFileSync("rust-toolchain.toml", "utf8"))[1];
  let rustc = "";
  try {
    rustc = execFileSync("rustc", ["+stable", "-vV"], { encoding: "utf8" });
  } catch {}
  if (rustc.startsWith(`rustc ${channel} `)) {
    env.RUSTUP_TOOLCHAIN = "stable";
  } else {
    execFileSync("rustup", ["toolchain", "install", channel, "--profile", "minimal", "--component", "clippy,rustfmt"], { stdio: "inherit" });
    env.RUSTUP_TOOLCHAIN = channel;
    rustc = execFileSync("rustc", [`+${channel}`, "-vV"], { encoding: "utf8" });
  }
  const deps = blobs(...listed("ls-files", "Cargo.lock", "*Cargo.toml").split("\n"));
  const sources = blobs("crates", "apps/desktop/src-tauri");
  name(shard ? `${job}-${shard}` : job, [rustc, ...compilers(), JSON.stringify(env), scripts()], deps, sources);
}

appendFileSync(process.env.GITHUB_ENV, Object.entries(env).map(([k, v]) => `${k}=${v}\n`).join(""));
appendFileSync(process.env.GITHUB_PATH, paths.map((p) => `${p}\n`).join(""));
appendFileSync(process.env.GITHUB_OUTPUT, Object.entries(outputs).map(([k, v]) => `${k}<<END\n${v}\nEND\n`).join(""));
console.log({ paths, env, outputs });

/** Exact first, then the newest that differs in the last part, and so on; `tools` always match. */
function name(prefix, tools, ...parts) {
  const all = [prefix, digest(tools.join("\n")), ...parts.map((p) => digest(p).slice(0, 12))];
  outputs.key = all.join("-");
  outputs["restore-keys"] = parts.slice(1).map((_, i) => `${all.slice(0, all.length - 1 - i).join("-")}-`).join("\n");
}

/** What compiles and links the C parts, which cargo does not track. */
function compilers() {
  const found = [];
  const studio = "C:\\Program Files\\Microsoft Visual Studio";
  for (const year of list(studio)) {
    for (const edition of list(path.join(studio, year))) {
      found.push(...list(path.join(studio, year, edition, "VC\\Tools\\MSVC")).map((v) => `msvc ${v}`));
    }
  }
  return [...found, ...list("C:\\Program Files (x86)\\Windows Kits\\10\\Lib").map((v) => `sdk ${v}`)];
}

function list(dir) {
  return existsSync(dir) ? readdirSync(dir).sort() : [];
}

function scripts() {
  return blobs("tools/ci");
}

function blobs(...names) {
  return listed("ls-tree", "HEAD", ...names.filter(Boolean));
}

function listed(...args) {
  return execFileSync("git", args, { encoding: "utf8" });
}

function digest(text) {
  return createHash("sha256").update(text).digest("hex").slice(0, 16);
}

function newest(a, b) {
  return b.localeCompare(a, "en", { numeric: true });
}
