// Fails when a Rust test sleeps by itself instead of through feresa-testing: node tools/ci/waits.mjs
// A time that is long enough here is too short on a busier machine, and such a test fails at random.
import { execFileSync } from "node:child_process";
import path from "node:path";
import { lineOf, readRust, testParts } from "./rust-source.mjs";

// Its tests need a real window and are run by hand, never by CI.
const BY_HAND = "apps/desktop/src-tauri/src/browser/real_window";
const SLEEP = /\b(?:sleep|sleep_until|park_timeout)\s*(?:\(|as\b)/g;

const root = new URL("../..", import.meta.url);
// With files git does not have yet.
const files = execFileSync("git", ["ls-files", "-co", "--exclude-standard", "*.rs"], { cwd: root, encoding: "utf8", maxBuffer: 1 << 28 })
  .split("\n")
  .filter((f) => f && !f.startsWith("crates/testing/") && !f.startsWith(BY_HAND));
const code = new Map();
for (const file of new Set(files)) {
  try {
    code.set(file, readRust(new URL(file, new URL(`${root}/`))));
  } catch (error) {
    if (error.code !== "ENOENT") throw error; // deleted, and not yet for git
  }
}

const whole = new Set([...code.keys()].filter((f) => /(^|\/)tests(\/|\.rs$)/.test(f)));
const parts = new Map([...code].map(([file, text]) => [file, testParts(text)]));
for (const [file, { modules }] of parts) {
  const { dir, name } = path.posix.parse(file);
  const inside = ["mod", "lib", "main"].includes(name) ? dir : `${dir}/${name}`;
  for (const module of modules) {
    for (const f of code.keys()) if (f === `${inside}/${module}.rs` || f.startsWith(`${inside}/${module}/`)) whole.add(f);
  }
}

const found = [];
for (const [file, text] of code) {
  for (const sleep of text.matchAll(SLEEP)) {
    const line = lineOf(text, sleep.index);
    if (whole.has(file) || parts.get(file).ranges.some(([from, to]) => from <= line && line <= to)) found.push([file, line]);
  }
}
for (const [file, line] of found) console.log(`::error file=${file},line=${line}::${file}:${line}: a test may not sleep`);
if (found.length) {
  console.log(
    'Wait for the state the test needs: feresa_testing::until("what", || it_is_there).await. When only time will do ' +
      '(nothing may happen, a limit runs out), feresa_testing::pause(time, "why a slow machine can\'t fail this").await. ' +
      "Without a runtime: until_blocking, pause_blocking.",
  );
  process.exit(1);
}
console.log(`waits: no test sleeps by itself (${whole.size} test files and ${[...parts.values()].flatMap((p) => p.ranges).length} parts looked at)`);
