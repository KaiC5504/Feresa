// Runs one share of the Rust tests over and over on a busy machine, to find a test that fails now
// and then before it stops a merge: node tools/ci/nightly.mjs <shard> <minutes>
import { spawn, spawnSync } from "node:child_process";
import { constants, setPriority } from "node:os";

// Half of the runner's four cores. With more, tests time out that never do in CI.
const BUSY = 2;

const [shard, minutes] = process.argv.slice(2);
if (!(Number(minutes) > 0)) {
  console.error("usage: node tools/ci/nightly.mjs <shard> <minutes>");
  process.exit(2);
}
const round = (...flags) => spawnSync(process.execPath, ["tools/ci/rust-tests.mjs", shard, ...flags], { stdio: "inherit" }).status;
if (round("--build-only") !== 0) process.exit(1);

const busy = Array.from({ length: BUSY }, () => {
  const child = spawn(process.execPath, ["-e", "for(;;);"], { stdio: "ignore" });
  // A child starts below normal here, as this does, and would then give way to the tests.
  setPriority(child.pid, constants.priority.PRIORITY_NORMAL);
  return child;
});
const end = Date.now() + Number(minutes) * 60_000;
let [rounds, failed] = [0, 0];
while (Date.now() < end) {
  rounds++;
  if (round() !== 0) failed++;
}
busy.forEach((child) => child.kill());
console.log(`${failed ? "::error::" : ""}${shard}: ${failed} of ${rounds} rounds failed`);
process.exit(failed ? 1 : 0);
