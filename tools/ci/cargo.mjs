// Runs cargo, and once more when the compiler breaks on its own incremental files:
// node tools/ci/cargo.mjs clippy --locked …
// A cached build of main with a change on top can make rustc stop with "encountered incremental
// compilation error", every time until those files are gone. Without them it compiles only what
// had changed anyway, so nothing else is built again.
import { spawn } from "node:child_process";
import { existsSync, readdirSync, rmSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const BROKEN = "encountered incremental compilation error";

/** Its exit code and what it wrote to stdout, which is passed on instead unless `quiet`. */
export async function cargo(args, { quiet = false } = {}) {
  const first = await once(args, quiet);
  if (first.code === 0 || !first.broken) return first;
  const dropped = dropIncremental();
  if (!dropped.length) return first;
  console.log(`cargo: the compiler broke on its incremental files; building again without ${dropped.join(", ")}`);
  return once(args, quiet);
}

function once(args, quiet) {
  const child = spawn("cargo", args, { stdio: ["ignore", quiet ? "pipe" : "inherit", "pipe"] });
  let [out, broken, tail] = ["", false, ""];
  child.stdout?.setEncoding("utf8").on("data", (chunk) => (out += chunk));
  child.stderr.setEncoding("utf8").on("data", (chunk) => {
    process.stderr.write(chunk);
    tail = (tail + chunk).slice(-BROKEN.length - chunk.length);
    broken ||= tail.includes(BROKEN);
  });
  return new Promise((resolve, reject) => {
    child.on("error", reject);
    child.on("close", (code) => resolve({ code, out, broken }));
  });
}

function dropIncremental() {
  const target = process.env.CARGO_TARGET_DIR ?? "target";
  const profiles = existsSync(target) ? readdirSync(target) : [];
  const folders = profiles.map((it) => path.join(target, it, "incremental")).filter(existsSync);
  for (const folder of folders) rmSync(folder, { recursive: true, force: true });
  return folders;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  process.exitCode = (await cargo(process.argv.slice(2))).code ?? 1;
}
