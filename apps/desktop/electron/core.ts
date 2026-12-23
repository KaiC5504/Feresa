import { spawn } from "node:child_process";
import { readFile } from "node:fs/promises";
import { connect } from "node:net";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import type { CoreEndpoint } from "../src/shell/host";

const START_WAIT_MS = 10_000;
const POLL_MS = 25;
const CONNECT_WAIT_MS = 250;
/** feresa-core's exit code when another core holds the data folder's lock. */
const ALREADY_RUNNING = 3;

function isRunning(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "EPERM";
  }
}

function answers(port: number): Promise<boolean> {
  return new Promise((resolve) => {
    const socket = connect({ host: "127.0.0.1", port, timeout: CONNECT_WAIT_MS });
    const end = (does: boolean) => {
      socket.destroy();
      resolve(does);
    };
    socket.once("connect", () => end(true));
    socket.once("error", () => end(false));
    socket.once("timeout", () => end(false));
  });
}

async function answering(text: string): Promise<CoreEndpoint | undefined> {
  try {
    const { port, token, pid } = JSON.parse(text) as { port: number; token: string; pid: number };
    return isRunning(pid) && (await answers(port)) ? { port, token } : undefined;
  } catch {
    return undefined;
  }
}

/** Uses a running core if its instance file answers, otherwise starts one and waits for it. */
export async function ensureCore(dataDir: string, coreExe: string, dev: boolean): Promise<CoreEndpoint> {
  const instance = join(dataDir, "core.json");
  const read = () => readFile(instance, "utf8").catch(() => undefined);
  // The core removes its file only on a clean stop, so after a reboot or a kill it is stale.
  let stale = await read();
  const running = stale === undefined ? undefined : await answering(stale);
  if (running !== undefined) return running;

  let ended: string | undefined;
  // Node ends its other children with itself on Windows; the core outlives this window.
  const core = spawn(coreExe, ["--data-dir", dataDir, ...(dev ? ["--dev"] : [])], {
    detached: true,
    stdio: "ignore",
    windowsHide: true,
  });
  core.once("error", (error) => (ended = `Cannot start the Feresa core (${coreExe}): ${error.message}`));
  core.once("exit", (code) => {
    if (code === ALREADY_RUNNING) stale = undefined;
    else ended = `The Feresa core (${coreExe}) exited with code ${code} before it answered; its log is in ${join(dataDir, "logs")}.`;
  });
  core.unref();

  const deadline = Date.now() + START_WAIT_MS;
  while (Date.now() < deadline) {
    const text = await read();
    const endpoint = text === undefined || text === stale ? undefined : await answering(text);
    if (endpoint !== undefined) return endpoint;
    if (ended !== undefined) throw new Error(ended);
    await sleep(POLL_MS);
  }
  throw new Error(`The Feresa core (${coreExe}) did not answer within ${START_WAIT_MS / 1000} s; its log is in ${join(dataDir, "logs")}.`);
}
