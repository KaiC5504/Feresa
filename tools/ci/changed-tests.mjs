// Finds the Rust tests that are new or edited since a commit.
import { execFileSync } from "node:child_process";
import { readRust, testsIn } from "./rust-source.mjs";

/** `{ file, name }` of each, with the file as git names it. Moving a test does not count. */
export function changedTests(commit) {
  const git = (...args) => execFileSync("git", args, { encoding: "utf8", maxBuffer: 1 << 28 });
  const root = git("rev-parse", "--show-toplevel").trim();
  const diff = git("diff", "--no-color", "--no-ext-diff", "--src-prefix=a/", "--dst-prefix=b/", "-U0", "-M", commit, "--", ":/*.rs");
  const found = [];
  for (const part of diff.split(/^diff --git /m).slice(1)) {
    const file = /^\+\+\+ b\/(.+?)\s*$/m.exec(part)?.[1];
    if (!file) continue; // deleted, or only renamed
    const changes = [...part.matchAll(/^@@ -\S+ \+(\d+)(?:,(\d+))? @@/gm)].map(([, from, lines]) => {
      // Where lines were only taken out, git names the line before them.
      const taken = lines === "0";
      return [Number(from), Number(from) + (taken ? 1 : Number(lines ?? 1) - 1), taken];
    });
    for (const test of testsIn(readRust(`${root}/${file}`))) {
      const touched = ([from, to, taken]) => (taken ? test.from <= from && to <= test.to : from <= test.to && test.from <= to);
      if (changes.some(touched)) found.push({ file, name: test.name });
    }
  }
  return found;
}
