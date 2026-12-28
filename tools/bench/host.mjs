// The other end of host.ps1.

import { spawn } from "node:child_process";
import { join } from "node:path";
import { createInterface } from "node:readline";

export class Host {
  #waiting = [];

  static async open() {
    const host = new Host();
    host.program = spawn("pwsh", ["-NoProfile", "-File", join(import.meta.dirname, "host.ps1")], { stdio: ["pipe", "pipe", "inherit"], windowsHide: true });
    const lines = createInterface({ input: host.program.stdout });
    const ready = new Promise((done, fail) => host.#waiting.push({ done, fail }));
    lines.on("line", (line) => {
      const { done, fail } = host.#waiting.shift();
      const answer = JSON.parse(line);
      if (answer.error) fail(new Error(answer.error));
      else done(answer);
    });
    host.program.on("exit", () => host.#waiting.splice(0).forEach(({ fail }) => fail(new Error("the host ended"))));
    await ready;
    return host;
  }

  ask(op, more = {}) {
    return new Promise((done, fail) => {
      this.#waiting.push({ done, fail });
      this.program.stdin.write(`${JSON.stringify({ op, ...more })}\n`);
    });
  }

  start(exe, args, cwd, env) {
    const line = [exe, ...args].map((one) => (/[\s"]/.test(one) ? `"${one.replaceAll('"', '\\"')}"` : one)).join(" ");
    return this.ask("start", { line, cwd, env });
  }

  /** Every program of the run, those a program left behind included. */
  async sample() {
    return this.ask("sample");
  }

  /** What the whole PC's processor did over `ms`, in per cent. */
  async load(ms = 1_000) {
    const before = await this.ask("load");
    await new Promise((done) => setTimeout(done, ms));
    const after = await this.ask("load");
    return 100 * (1 - (after.idle - before.idle) / (after.total - before.total));
  }

  /** Ends the host, and with it all it started. */
  close() {
    this.program.stdin.end();
    return new Promise((done) => (this.program.exitCode === null ? this.program.once("exit", done) : done()));
  }
}
