// Puts a packed window beside the data it is for, where the installed feresa.exe of the same build
// starts it from (`crates/shell/src/window_files.rs`).
//
//   node tools/electron/place.mjs <packed folder> <name> <data folder>

import { copyFileSync, existsSync, linkSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { dirname, join, relative } from "node:path";

/** Written last; a folder without it is not used. */
const WHOLE = "whole";

export function placeWindow(from, name, dataDir) {
  const all = join(dataDir, "window");
  const to = join(all, name);
  if (existsSync(join(to, WHOLE))) return to;
  rmSync(to, { recursive: true, force: true });
  mkdirSync(to, { recursive: true });
  const others = readdirSync(all)
    .map((other) => join(all, other))
    .filter((other) => existsSync(join(other, WHOLE)));
  for (const entry of readdirSync(from, { recursive: true, withFileTypes: true })) {
    if (!entry.isFile()) continue;
    const file = join(entry.parentPath, entry.name);
    const path = relative(from, file);
    mkdirSync(dirname(join(to, path)), { recursive: true });
    // Electron's own files are 300 MB and seldom change; a link to the other build's takes no room.
    const same = others.map((other) => join(other, path)).find((other) => isSame(other, file));
    if (same === undefined) copyFileSync(file, join(to, path));
    else linkSync(same, join(to, path));
  }
  writeFileSync(join(to, WHOLE), "");
  return to;
}

function isSame(one, other) {
  return existsSync(one) && statSync(one).size === statSync(other).size && readFileSync(one).equals(readFileSync(other));
}

if (process.argv[1] === import.meta.filename) {
  const [from, name, dataDir] = process.argv.slice(2);
  if (dataDir === undefined) throw new Error("say which folder, its name and the data folder");
  console.log(placeWindow(from, name, dataDir));
}
