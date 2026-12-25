// Puts a packed window beside the data it is for, where the installed feresa.exe of the same build
// starts it from (`crates/shell/src/window_files.rs`).
//
//   node tools/electron/place.mjs <packed folder> <name> <data folder>

import { createHash } from "node:crypto";
import { copyFileSync, existsSync, linkSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { dirname, join, relative, sep } from "node:path";

/** Written last; a folder without it is not used. */
const WHOLE = "whole";

/** What a window that runs can take in: the interface, and the program without its starter. */
const CHANGES = ["page", "code"].map((part) => join("resources", "app", part) + sep);

/** The name of a packed window, which changes with anything in it. */
export const nameOf = (folder) => hashOf(folder, () => true);

/** The same for what stays with a window: one that runs can take in a build with the same (`window_files.rs`). */
export const programOf = (folder) => hashOf(folder, (path) => !CHANGES.some((part) => path.startsWith(part)));

function hashOf(folder, counts) {
  const all = createHash("sha256");
  const files = readdirSync(folder, { recursive: true, withFileTypes: true }).filter((entry) => entry.isFile());
  for (const path of files.map((entry) => join(entry.parentPath, entry.name)).sort()) {
    if (!counts(relative(folder, path))) continue;
    all.update(relative(folder, path).split(sep).join("/"));
    all.update(createHash("sha256").update(readFileSync(path)).digest());
  }
  return all.digest("hex").slice(0, 16);
}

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
  writeFileSync(join(to, WHOLE), programOf(from));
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
