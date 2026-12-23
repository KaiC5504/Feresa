// Lets cargo trust a restored target folder exactly as far as the sources are the same.
//   node tools/ci/sources.mjs stamp     before a build that will be cached
//   node tools/ci/sources.mjs restore   after restoring that cache into a fresh checkout
// Cargo rebuilds what is newer than its last build, and a checkout makes every file new. `stamp`
// dates all files long ago and records what git says each one holds; `restore` gives that date
// back only to files that still hold the same. Everything else stays new, so it is rebuilt.
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import path from "node:path";

const RECORD = "target/ci-sources.json";
const TRIMMED = "target/ci-trimmed.json"; // written by trim.mjs
const LONG_AGO = new Date("2001-01-01T00:00:00Z");
const mode = process.argv[2];

const now = {};
for (const line of git("ls-files", "-s", "-z").split("\0").filter(Boolean)) {
  const [, mode, blob, file] = /^(\d+) (\w+) \d\t(.*)$/s.exec(line);
  now[file] = `${mode} ${blob}`;
}
// git's own view of the files must be the checkout's, or a changed file could be called the same.
const dirty = git("status", "--porcelain", "--untracked-files=no").trim();
if (dirty) fail(`the checkout has changes:\n${dirty}`);

if (mode === "stamp") {
  for (const file of Object.keys(now)) utimesSync(file, LONG_AGO, LONG_AGO);
  stampFolders(Object.keys(now));
  mkdirSync("target", { recursive: true });
  writeFileSync(RECORD, JSON.stringify({ digest: process.env.CI_BUILD_DIGEST, files: now }));
  console.log(`sources: stamped ${Object.keys(now).length} files`);
} else if (mode === "restore") {
  const { digest, files: before } = existsSync(RECORD) ? JSON.parse(readFileSync(RECORD, "utf8")) : {};
  if (!digest || digest !== process.env.CI_BUILD_DIGEST) {
    rmSync("target", { recursive: true, force: true });
    rmSync(path.join(process.env.CARGO_HOME, "registry"), { recursive: true, force: true });
    console.log(`sources: ${digest ? "the cache is from other tools" : "nothing restored"}, building from scratch`);
    process.exit(0);
  }
  const changed = new Set([...Object.keys(now), ...Object.keys(before)].filter((f) => now[f] !== before[f]));
  // Line endings on disk follow .gitattributes, so git's ids stop telling files apart.
  const attributes = [...changed].some((f) => path.posix.basename(f) === ".gitattributes");
  const packages = Object.keys(now).filter((f) => path.posix.basename(f) === "Cargo.toml").map(folder);
  const packageOf = (f) => packages.filter((dir) => f.startsWith(dir)).sort((a, b) => b.length - a.length)[0];
  // A build script or its macros may read any file beside it, and clippy's settings reach every
  // file below them, without cargo knowing. Nor does it look for new files: a second file for a
  // module is an error only once the package is compiled again.
  const renewed = [
    ...[...changed].filter((f) => f.endsWith(".rs") && !(f in before)).map(packageOf),
    ...Object.keys(now)
      .filter((f) => path.posix.basename(f) === "build.rs")
      .map(folder)
      .filter((dir) => [...changed].some((f) => f.startsWith(dir))),
    ...[...changed].filter((f) => /^\.?clippy\.toml$/.test(path.posix.basename(f))).map(folder),
  ];
  const same = attributes ? [] : Object.keys(now).filter((f) => !changed.has(f) && !renewed.some((d) => d !== undefined && f.startsWith(d)));
  for (const file of same) utimesSync(file, LONG_AGO, LONG_AGO);
  // Other dependencies, features or shards may need a cut-down package compiled again: cargo fetches
  // it whole.
  if ([...changed].some((f) => /(^|\/)(Cargo\.(toml|lock)|rust-tests\.mjs)$/.test(f)) && existsSync(TRIMMED)) {
    for (const dir of JSON.parse(readFileSync(TRIMMED, "utf8"))) rmSync(dir, { recursive: true, force: true });
  }
  const fresh = new Set(same);
  stampFolders(same, Object.keys(now).filter((f) => !fresh.has(f)).concat([...changed]));
  console.log(`sources: ${same.length} files as cached, ${changed.size} changed${changed.size && changed.size < 30 ? `: ${[...changed].join(", ")}` : ""}`);
} else {
  fail("say stamp or restore");
}

/** A folder keeps the old date only when nothing under it is new. */
function stampFolders(files, newFiles = []) {
  const touched = new Set(newFiles.flatMap(parents));
  for (const dir of new Set(files.flatMap(parents))) if (!touched.has(dir)) utimesSync(dir, LONG_AGO, LONG_AGO);
}

/** `a/b/` for `a/b/file`, and nothing for a file at the top, which every path starts with. */
function folder(file) {
  const dir = path.posix.dirname(file);
  return dir === "." ? "" : `${dir}/`;
}

function parents(file) {
  const dirs = [];
  for (let dir = path.posix.dirname(file); dir !== "."; dir = path.posix.dirname(dir)) dirs.push(dir);
  return dirs;
}

function git(...args) {
  return execFileSync("git", args, { encoding: "utf8", maxBuffer: 1 << 28 });
}

function fail(message) {
  console.error(`sources: ${message}`);
  process.exit(1);
}
