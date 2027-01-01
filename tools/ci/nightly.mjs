// Runs one share of the Rust tests over and over on a busy machine, to find a test that fails now
// and then before it stops a merge: node tools/ci/nightly.mjs <shard> <minutes>
import { spawnSync } from "node:child_process";
import { constants } from "node:os";
import { makeBusy } from "./busy.mjs";

const [shard, minutes] = process.argv.slice(2);
if (!(Number(minutes) > 0)) {
  console.error("usage: node tools/ci/nightly.mjs <shard> <minutes>");
  process.exit(2);
}
const round = (...flags) => spawnSync(process.execPath, ["tools/ci/rust-tests.mjs", shard, ...flags], { stdio: "inherit" }).status;
if (round("--build-only") !== 0) process.exit(1);

// Most of the core's tests run below normal, and would get far less than a busy machine leaves them.
makeBusy(shard === "core" ? constants.priority.PRIORITY_BELOW_NORMAL : undefined);
const end = Date.now() + Number(minutes) * 60_000;
let [rounds, failed] = [0, 0];
while (Date.now() < end) {
  rounds++;
  if (round() !== 0) failed++;
}
console.log(`${failed ? "::error::" : ""}${shard}: ${failed} of ${rounds} rounds failed`);
process.exit(failed ? 1 : 0);
