// Shrinks the build that goes into the cache. Cargo opens every dependency's manifest, but reads
// a dependency's code only to compile it, and that is done. Packages with a build script stay
// whole: cargo checks the dates of the files their scripts named.
import { existsSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";

const KEEP = new Set(["Cargo.toml", ".cargo-ok", path.join("src", "lib.rs")]);
const registry = path.join(process.env.CARGO_HOME, "registry");
const trimmed = [];
for (const index of readdirSync(path.join(registry, "src"))) {
  for (const name of readdirSync(path.join(registry, "src", index))) {
    const dir = path.join(registry, "src", index, name);
    if (existsSync(path.join(dir, "build.rs")) || /^build = "/m.test(readFileSync(path.join(dir, "Cargo.toml"), "utf8"))) continue;
    for (const entry of readdirSync(dir, { recursive: true, withFileTypes: true })) {
      const file = path.join(entry.parentPath, entry.name);
      if (!entry.isDirectory() && !KEEP.has(path.relative(dir, file))) rmSync(file);
    }
    trimmed.push(dir);
  }
}
rmSync(path.join(registry, "cache"), { recursive: true, force: true });
writeFileSync("target/ci-trimmed.json", JSON.stringify(trimmed));
console.log(`trim: ${trimmed.length} packages cut to their manifests`);
