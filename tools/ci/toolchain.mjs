// Copies what CI uses of the runner's own Rust toolchain into RUNNER_TEMP/toolchain, to be cached.
// The first read of it from the runner's C: drive takes about 20 s; downloading it takes 2 or 3.
import { execFileSync } from "node:child_process";
import { cpSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";

const run = (...args) => execFileSync("rustc", args, { encoding: "utf8" });
const from = run("--print", "sysroot").trim();
const to = path.join(process.env.RUNNER_TEMP, "toolchain");
rmSync(to, { recursive: true, force: true });
for (const dir of ["bin", "lib/rustlib/etc", "lib/rustlib/x86_64-pc-windows-msvc"]) {
  cpSync(path.join(from, dir), path.join(to, dir), { recursive: true, filter: (file) => !file.endsWith(".pdb") });
}
writeFileSync(path.join(to, "ci-version"), run("-vV"));
