// Shrinks the build that goes into the cache. Cargo opens every dependency's manifest, but reads
// a dependency's code only to compile it, and that is done. Packages with a build script stay
// whole: cargo checks the dates of the files their scripts named. sources.mjs undoes this when
// the dependencies change.
import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";

const registry = path.join(process.env.CARGO_HOME, "registry");
const trimmed = [];
for (const index of readdirSync(path.join(registry, "src"))) {
  const downloads = path.join(registry, "cache", index);
  rmSync(downloads, { recursive: true, force: true });
  mkdirSync(downloads, { recursive: true });
  for (const name of readdirSync(path.join(registry, "src", index))) {
    const dir = path.join(registry, "src", index, name);
    // Cargo downloads a package again only when this file is missing or empty.
    const download = path.join(downloads, `${name}.crate`);
    writeFileSync(download, "-");
    trimmed.push(download);
    const manifest = readFileSync(path.join(dir, "Cargo.toml"), "utf8");
    if (existsSync(path.join(dir, "build.rs")) || /^build = "/m.test(manifest)) continue;
    // An older manifest leaves its targets for cargo to find by file name.
    const named = /^autobins = false/m.test(manifest);
    for (const entry of readdirSync(dir, { recursive: true, withFileTypes: true })) {
      if (entry.isDirectory()) continue;
      const file = path.join(entry.parentPath, entry.name);
      const inside = path.relative(dir, file).replaceAll("\\", "/");
      if (["Cargo.toml", ".cargo-ok", "src/lib.rs"].includes(inside)) continue;
      if (!named && /^(src\/main|src\/bin\/.*|examples\/.*|tests\/.*|benches\/.*)\.rs$/.test(inside)) continue;
      rmSync(file);
    }
    trimmed.push(dir);
  }
}
writeFileSync("target/ci-trimmed.json", JSON.stringify(trimmed));
console.log(`trim: ${trimmed.length / 2} packages`);
