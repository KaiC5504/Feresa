// Claude Code alone, in a pseudo terminal. Times end when the text stands in the terminal's lines: what a terminal
// window adds to draw them, a frame or so, is not in them.

import { createRequire } from "node:module";
import { claudeExe, now, place } from "./lib.mjs";
import { join } from "node:path";

const require = createRequire(join(place, "pty", "package.json"));

export class Terminal {
  static async open(host, home, args = []) {
    const pty = require("node-pty");
    const { Terminal: Screen } = require("@xterm/headless");
    const one = new Terminal();
    one.screen = new Screen({ cols: 140, rows: 45, scrollback: 5000, allowProposedApi: true });
    one.began = now();
    one.pty = pty.spawn(claudeExe, args, { cols: 140, rows: 45, cwd: home.project, env: { ...home.env, TERM: "xterm-256color" }, name: "xterm-256color" });
    one.watching = new Set();
    one.pty.onData((data) => {
      // The screen has the text only at a later tick, which on Windows can be 16 ms away.
      const at = now();
      one.screen.write(data, () => one.watching.forEach((look) => look(at)));
    });
    one.screen.onData((data) => one.pty.write(data));
    one.ended = new Promise((done) => one.pty.onExit(done));
    await host.ask("adopt", { pid: one.pty.pid });
    return one;
  }

  text() {
    const buffer = this.screen.buffer.active;
    const lines = [];
    for (let y = buffer.baseY; y < buffer.baseY + this.screen.rows; y++) lines.push(buffer.getLine(y)?.translateToString(true) ?? "");
    return lines.join("\n");
  }

  /** When `holds` was first true of what the screen says. */
  when(holds, ms) {
    return new Promise((done) => {
      const end = (at) => {
        clearTimeout(timer);
        this.watching.delete(look);
        done(at);
      };
      const look = (at) => holds(this.text()) && end(at);
      const timer = setTimeout(() => end(null), ms);
      this.watching.add(look);
      look(now());
    });
  }

  async say(text) {
    this.pty.write(text);
    await this.when((all) => all.includes(text), 5_000);
    const at = now();
    this.pty.write("\r");
    return at;
  }
}
