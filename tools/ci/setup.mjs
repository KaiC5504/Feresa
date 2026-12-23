// Readies a hosted Windows runner for one CI job: node tools/ci/setup.mjs rust | web
// It sets the job's environment and works out `digest`, which stands for everything a cached
// build depends on that cargo does not check itself. sources.mjs drops a cache of another digest.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { appendFileSync, existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { open } from "node:fs/promises";
import { homedir } from "node:os";
import path from "node:path";

const job = process.argv[2];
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
  const version = list(installed).filter((v) => v.startsWith(`${wanted}.`)).sort(newest)[0];
  if (version) paths.push(path.join(installed, version, "x64"));
  else outputs["install-node"] = wanted;
  outputs.modules = digest([version ?? wanted, git("ls-tree", "HEAD", "apps/desktop/package.json", "apps/desktop/package-lock.json")]);
} else {
  Object.assign(env, {
    CARGO_HOME: path.join(temp, "cargo"),
    CARGO_TERM_COLOR: "always",
    CARGO_INCREMENTAL: "1",
    // No debug info: panics keep file and line without it, and it is most of what gets linked.
    CARGO_PROFILE_DEV_DEBUG: "0",
    CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER: "rust-lld",
    CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS: "-Clink-arg=/DEBUG:NONE",
  });
  // The workspace optimises these for people who run a debug build; the tests need it far less than
  // a build from nothing needs the time.
  const optimised = readFileSync("Cargo.toml", "utf8").matchAll(/^\[profile\.dev\.package\.([\w-]+)\]/gm);
  mkdirSync(env.CARGO_HOME, { recursive: true });
  writeFileSync(path.join(env.CARGO_HOME, "config.toml"), [...optimised].map(([table]) => `${table}\nopt-level = 0\n`).join("\n"));
  // Git's launcher starts a second program for every command; this is the git it starts.
  const real = "C:\\Program Files\\Git\\ucrt64\\bin";
  if (existsSync(path.join(real, "git.exe"))) paths.push(real);

  const channel = /channel\s*=\s*"([^"]+)"/.exec(readFileSync("rust-toolchain.toml", "utf8"))[1];
  outputs.rust = channel;
  let sysroot = path.join(temp, "toolchain");
  const cached = path.join(sysroot, "ci-version");
  let version = existsSync(cached) ? readFileSync(cached, "utf8") : "";
  if (!version.startsWith(`rustc ${channel} `)) {
    // The runner's own copy, when it is the right one.
    let name = "stable";
    await readAhead(path.join(homedir(), ".rustup", "toolchains", "stable-x86_64-pc-windows-msvc"));
    if (!rustc(name, "-vV").startsWith(`rustc ${channel} `)) {
      name = channel;
      execFileSync("rustup", ["toolchain", "install", name, "--profile", "minimal", "--component", "clippy,rustfmt"], { stdio: "inherit" });
    }
    version = rustc(name, "-vV");
    sysroot = rustc(name, "--print", "sysroot").trim();
  }
  // Straight to the toolchain: rustup's stand-ins look it up again for every crate compiled.
  const bin = path.join(sysroot, "bin");
  paths.push(bin);
  const metadata = execFileSync(path.join(bin, "cargo.exe"), ["metadata", "--no-deps", "--locked", "--format-version", "1"], {
    encoding: "utf8",
    env: { ...process.env, ...env, PATH: `${bin};${process.env.PATH}` },
    maxBuffer: 1 << 28,
  });
  writeFileSync(path.join(temp, "cargo-metadata.json"), metadata);
  env.CI_BUILD_DIGEST = digest([
    version,
    ...compilers(),
    JSON.stringify(env),
    // Not rust-tests.mjs: cargo itself sees when it is asked for another build.
    git("ls-tree", "-r", "HEAD", ...["setup", "sources", "toolchain", "trim"].map((it) => `tools/ci/${it}.mjs`), ".cargo/"),
    // How files land on disk, which their git ids say nothing about.
    git("config", "--default", "", "--get", "core.autocrlf"),
  ]);
}

appendFileSync(process.env.GITHUB_ENV, Object.entries(env).map(([k, v]) => `${k}=${v}\n`).join(""));
appendFileSync(process.env.GITHUB_PATH, paths.map((p) => `${p}\n`).join(""));
appendFileSync(process.env.GITHUB_OUTPUT, Object.entries(outputs).map(([k, v]) => `${k}=${v}\n`).join(""));
console.log({ paths, env, outputs });

/** Loading the compiler from the runner's C: drive page by page takes 20 s; read in big blocks
 *  at once, all of it is in memory after 4. */
async function readAhead(toolchain) {
  const block = 1 << 20;
  const blocks = [];
  for (const dir of ["bin", "lib\\rustlib\\x86_64-pc-windows-msvc"].map((d) => path.join(toolchain, d)).filter(existsSync)) {
    for (const entry of readdirSync(dir, { recursive: true, withFileTypes: true })) {
      if (!entry.isFile() || entry.name.endsWith(".pdb")) continue;
      const file = await open(path.join(entry.parentPath, entry.name));
      const { size } = await file.stat();
      const left = { file, reads: Math.ceil(size / block) };
      if (!left.reads) await file.close();
      for (let at = 0; at < size; at += block) blocks.push({ left, at });
    }
  }
  const reader = async () => {
    const buffer = Buffer.alloc(block);
    for (let next = blocks.shift(); next; next = blocks.shift()) {
      await next.left.file.read(buffer, 0, block, next.at);
      if (--next.left.reads === 0) await next.left.file.close();
    }
  };
  await Promise.all(Array.from({ length: 16 }, reader));
}

function rustc(toolchain, ...args) {
  try {
    return execFileSync("rustc", [`+${toolchain}`, ...args], { encoding: "utf8" });
  } catch {
    return "";
  }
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

function git(...args) {
  return execFileSync("git", args, { encoding: "utf8" });
}

function digest(parts) {
  return createHash("sha256").update(parts.join("\n")).digest("hex").slice(0, 16);
}

function newest(a, b) {
  return b.localeCompare(a, "en", { numeric: true });
}
