// Keeps part of the machine busy, so that tests meet the delays that show which of them count on speed.
import { spawn } from "node:child_process";
import { constants, setPriority } from "node:os";

// Half of the runner's four cores. With more, tests time out that never do in CI.
const PROGRAMS = 2;

/** Until this process ends. */
export function makeBusy(priority = constants.priority.PRIORITY_NORMAL) {
  const programs = Array.from({ length: PROGRAMS }, () => {
    const child = spawn(process.execPath, ["-e", "for(;;);"], { stdio: "ignore" });
    // A child starts below normal on a runner, as this does, and would then give way to the tests.
    setPriority(child.pid, priority);
    // Or it would keep this process from ending.
    child.unref();
    return child;
  });
  process.on("exit", () => programs.forEach((child) => child.kill()));
}
