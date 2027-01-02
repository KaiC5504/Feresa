// Keeps part of the machine busy, so that tests meet the delays that show which of them count on speed.
import { spawn } from "node:child_process";
import { constants, setPriority } from "node:os";

// Half of the runner's four cores. With more, tests time out that never do in CI.
const PROGRAMS = 2;

/** Until this process ends. */
export function makeBusy() {
  const programs = Array.from({ length: PROGRAMS }, () => {
    const child = spawn(process.execPath, ["-e", "for(;;);"], { stdio: "ignore" });
    // As the tests: at normal it would leave them far less than a busy machine does.
    setPriority(child.pid, constants.priority.PRIORITY_BELOW_NORMAL);
    // Or it would keep this process from ending.
    child.unref();
    return child;
  });
  process.on("exit", () => programs.forEach((child) => child.kill()));
}
