import { type ChildProcessByStdio, spawn } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import { writeFile } from "node:fs/promises";
import { join } from "node:path";
import type { Readable, Writable } from "node:stream";
import { app, type BrowserWindow } from "electron";
import type { Simulator, SimulatorOrder, SimulatorState } from "../../src/simulator/shell";
import type { Commands, Shell } from "../shell";
import { PartReader } from "./parts";
import copySource from "./copy.m?raw";
import copying from "./copy.sh?raw";
import script from "./run.sh?raw";
import source from "./simulator.m?raw";
import watching from "./watch.sh?raw";

const HOST = "mac";
const SSH = ["-o", "BatchMode=yes", "-o", "ConnectTimeout=10", "-o", "ServerAliveInterval=10", "-o", "ServerAliveCountMax=3", HOST];
const UNREACHED = 255;
/** A Mac asleep wakes from being asked, within a minute. */
const TRIES = 5;
const LONGEST = 1600;
const HERE_EVERY = 20_000;
const RESTS_FOR = 30 * 60_000;
/** A script connects several times, and the next one may come soon. */
const WATCHES_ON = 30_000;
const WATCHES_AGAIN = 5_000;
const versionOf = (source: string) => createHash("sha256").update(source).digest("hex").slice(0, 12);
const VERSION = versionOf(source);

type Ssh = ChildProcessByStdio<Writable, Readable, Readable>;
type Running = {
  ssh?: Ssh;
  begun: boolean;
  resting: boolean;
  ended: boolean;
  /** Its tab is closed, and only a command that still uses it keeps it. */
  leaving: boolean;
  rests?: NodeJS.Timeout;
};

const isUdid = (udid: unknown): udid is string => typeof udid === "string" && /^[0-9A-F-]{36}$/.test(udid);
const lines = (text: string) => text.replace(/\r/g, "").trim();

function connect(kind: "sim" | "plain"): Ssh {
  const ssh = spawn("ssh", [...SSH, `~/.mac-dev/bin/mac-run ${kind}`], { windowsHide: true, stdio: ["pipe", "pipe", "pipe"] });
  // It can go while something is being written to it; that it went is told by its end.
  ssh.stdin.on("error", () => {});
  return ssh;
}

/** A script with its `__NAMES__` filled in, as the Mac's bash reads it. */
const filled = (script: string, names: Record<string, string>) =>
  script.replace(/\r/g, "").replace(/__([A-Z]+)__/g, (_, name: string) => names[name]!.replace(/\r/g, ""));

/** The exit code, 255 also when there is no ssh to start. */
const ended = (ssh: Ssh) =>
  new Promise<number>((done) => {
    ssh.on("error", () => done(UNREACHED));
    ssh.on("close", (code) => done(code ?? UNREACHED));
  });

function unreached(said: string): string {
  if (/could not resolve|not known/i.test(said)) return "This PC's ssh knows no computer named “mac”.";
  if (/permission denied|host key/i.test(said)) return "The Mac did not let this PC in.";
  return "The Mac does not answer. It may be asleep, off or on another network.";
}

async function ask(what: string): Promise<Buffer> {
  for (let tries = 1; ; tries++) {
    const ssh = connect("plain");
    const out: Buffer[] = [];
    let said = "";
    ssh.stdout.on("data", (chunk: Buffer) => out.push(chunk));
    ssh.stderr.on("data", (chunk: Buffer) => (said += chunk));
    ssh.stdin.end(what);
    const code = await ended(ssh);
    if (code === 0) return Buffer.concat(out);
    if (code !== UNREACHED) throw new Error(lines(said) || lines(Buffer.concat(out).toString()) || "The Mac could not do that.");
    if (tries === TRIES || !/timed out|reset|closed/i.test(said)) throw new Error(unreached(said));
  }
}

type Listed = Record<string, { udid: string; name: string; state: string; deviceTypeIdentifier?: string }[]>;

/** The simulators in what `simctl list devices available -j` says. */
export function listed(json: string): Simulator[] {
  const { devices } = JSON.parse(json) as { devices: Listed };
  return Object.entries(devices).flatMap(([runtime, all]) => {
    const version = /\.iOS-([\d-]+)$/.exec(runtime)?.[1];
    if (version === undefined) return [];
    return all.filter(({ udid }) => isUdid(udid)).map(({ udid, name, state, deviceTypeIdentifier = "" }) => ({
      udid,
      name,
      system: `iOS ${version.replaceAll("-", ".")}`,
      pad: deviceTypeIdentifier.includes("iPad"),
      on: state === "Booted",
    }));
  });
}

/**
 * The Mac's simulators, each over a connection of its own that lasts as long as Feresa has it: its end, for whatever
 * reason, has the Mac shut down a simulator that Feresa started.
 */
export class Simulators {
  private readonly running = new Map<string, Running>();
  /** The one in view. */
  private front: string | undefined;
  /** Those Claude uses, whose picture goes on out of view. */
  private readonly claudes = new Set<string>();
  /** The commands' connections to the Mac, by this PC's port, and the simulators each was seen to use. */
  private readonly commandsUse = new Map<number, Set<string>>();
  /** All that the watch has said, which it says once: also of a port the core has not told of yet, or tells of again. */
  private readonly watched = new Map<number, Set<string>>();
  private watch: Ssh | undefined;
  private watchEnds: NodeJS.Timeout | undefined;
  private followed: BrowserWindow | undefined;

  constructor(private readonly shell: Shell) {
    setInterval(() => this.running.forEach((one) => this.tell(one, { do: "here" })), HERE_EVERY);
    shell.beforeExit(() => {
      this.watch?.kill();
      for (const udid of [...this.running.keys()]) this.leave(udid, this.isUsed(udid) ? { do: "keep" } : undefined);
    });
  }

  private say(state: SimulatorState) {
    this.shell.emit("feresa://simulator/state", state);
  }

  private tell({ ssh, begun }: Running, order: object) {
    if (begun && ssh?.stdin.writable) ssh.stdin.write(`${JSON.stringify(order)}\n`);
  }

  private async start(udid: string, one: Running) {
    this.say({ udid, state: "starting", step: "reaching" });
    let why: string | undefined;
    for (let tries = 1; !one.ended; tries++) {
      const ssh = connect("sim");
      one.ssh = ssh;
      let said = "";
      const reader = new PartReader({
        step: (step) => this.say({ udid, state: "starting", step }),
        begin: () => {
          one.begun = true;
          this.say({ udid, state: "running" });
          if (one.resting) this.tell(one, { do: "rest" });
        },
        part: (part) => this.shell.emit("feresa://simulator/part", { udid, ...part }),
      });
      ssh.stdout.on("data", (chunk: Buffer) => reader.push(chunk));
      ssh.stderr.on("data", (chunk: Buffer) => (said = (said + chunk).slice(-4_000)));
      ssh.stdin.write(filled(script, { UDID: udid, VERSION, TOKEN: randomUUID(), LONGEST: String(LONGEST), SOURCE: source }));
      const code = await ended(ssh);
      if (one.ended) break;
      const asleep = !one.begun && code === UNREACHED && /timed out|reset|closed/i.test(said);
      if (asleep && tries < TRIES) continue;
      why = code === UNREACHED ? (one.begun ? "The Mac went out of reach." : unreached(said)) : lines(said) || lines(reader.words) || "The simulator was shut down on the Mac.";
      break;
    }
    clearTimeout(one.rests);
    // One left and shown again at once has another connection by now.
    if (this.running.get(udid) !== one) return;
    this.running.delete(udid);
    this.say({ udid, state: "off", ...(why === undefined ? {} : { why }) });
  }

  private isUsed(udid: string) {
    return [...this.commandsUse.values()].some((used) => used.has(udid));
  }

  /** `ports` are all the connections to the Mac that sessions' commands have now. */
  private watchCommands(ports: number[]) {
    for (const port of this.commandsUse.keys()) if (!ports.includes(port)) this.commandsUse.delete(port);
    for (const port of ports) {
      if (!this.commandsUse.has(port)) this.commandsUse.set(port, new Set());
      for (const udid of this.watched.get(port) ?? []) this.uses(port, udid);
    }
    for (const [udid, one] of [...this.running]) if (one.leaving && !this.isUsed(udid)) this.leave(udid);
    clearTimeout(this.watchEnds);
    if (ports.length > 0) this.startWatch();
    else this.watchEnds = setTimeout(() => this.watch?.kill(), WATCHES_ON);
  }

  private uses(port: number, udid: string) {
    const used = this.commandsUse.get(port);
    if (used === undefined) return;
    used.add(udid);
    this.shell.emit("feresa://simulator/used", { port, udid });
  }

  private startWatch() {
    if (this.watch !== undefined) return;
    const ssh = connect("plain");
    this.watch = ssh;
    let rest = "";
    ssh.stdout.on("data", (chunk: Buffer) => {
      const said = (rest + chunk).split("\n");
      rest = said.pop()!;
      for (const line of said) {
        const [, what] = /^closed (simulator|emulator)$/.exec(line) ?? [];
        if (what !== undefined) this.shell.emit("feresa://simulator/closed", { what });
        const [, port, udid] = /^used (\d+) ([0-9A-F-]{36})$/.exec(line) ?? [];
        if (udid === undefined) continue;
        const known = this.watched.get(Number(port)) ?? new Set();
        if (known.has(udid)) continue;
        this.watched.set(Number(port), known.add(udid));
        this.uses(Number(port), udid);
      }
    });
    ssh.stderr.resume();
    ssh.stdin.end(watching.replace(/\r/g, ""));
    void ended(ssh).then(() => {
      this.watch = undefined;
      this.watched.clear();
      if (this.commandsUse.size > 0) this.watchEnds = setTimeout(() => this.startWatch(), WATCHES_AGAIN);
    });
  }

  private show(udid: string) {
    const one = this.running.get(udid);
    if (one === undefined) {
      const fresh: Running = { begun: false, resting: false, ended: false, leaving: false };
      this.running.set(udid, fresh);
      void this.start(udid, fresh);
      return;
    }
    clearTimeout(one.rests);
    one.resting = false;
    one.leaving = false;
    this.tell(one, { do: "show" });
    if (one.begun) this.say({ udid, state: "running" });
  }

  /** Hidden or minimized, the window shows no simulator either. */
  private follow(window: BrowserWindow) {
    if (this.followed === window) return;
    this.followed = window;
    const away = () => this.front !== undefined && !this.claudes.has(this.front) && this.rest(this.front);
    const back = () => this.front !== undefined && this.running.has(this.front) && this.show(this.front);
    for (const event of ["hide", "minimize"] as const) window.on(event as "hide", away);
    for (const event of ["show", "restore"] as const) window.on(event as "show", back);
  }

  private rest(udid: string) {
    const one = this.running.get(udid);
    if (one === undefined || one.resting) return;
    one.resting = true;
    this.tell(one, { do: "rest" });
    const over = () => {
      if (this.isUsed(udid)) {
        one.rests = setTimeout(over, RESTS_FOR);
        return;
      }
      this.leave(udid);
      this.say({ udid, state: "off", why: "It was out of view for 30 minutes." });
    };
    one.rests = setTimeout(over, RESTS_FOR);
  }

  /** Its tab is closed. A command that uses it has it until it ends. */
  private close(udid: string) {
    const one = this.running.get(udid);
    this.claudes.delete(udid);
    if (one === undefined || !this.isUsed(udid)) return this.leave(udid);
    this.rest(udid);
    one.leaving = true;
  }

  private leave(udid: string, last?: object) {
    const one = this.running.get(udid);
    if (one === undefined) return;
    this.running.delete(udid);
    one.ended = true;
    clearTimeout(one.rests);
    // Told before the program has begun, it waits in the connection for it.
    one.ssh?.stdin.end(last === undefined ? undefined : `${JSON.stringify(last)}\n`);
  }

  private async save(udid: string, name: string) {
    // simctl writes a picture only to a file.
    const picture = await ask(`f=$(mktemp); xcrun simctl io ${udid} screenshot --type=png "$f" > /dev/null 2>&1; cat "$f"; rm -f "$f"\n`);
    if (picture.length === 0) throw new Error("The simulator gave no picture.");
    const now = new Date();
    const at = [now.getFullYear(), now.getMonth() + 1, now.getDate(), now.getHours(), now.getMinutes(), now.getSeconds()].map((n) => String(n).padStart(2, "0"));
    const file = `${name.replace(/[^\p{L}\p{N} ()._-]/gu, "")} ${at.slice(0, 3).join("-")} ${at.slice(3).join(".")}.png`;
    await writeFile(join(app.getPath("downloads"), file), picture, { flag: "wx" });
    return file;
  }

  private readonly on =
    <T extends { udid: string }>(work: (args: T) => unknown) =>
    (args: T) => {
      if (!isUdid(args.udid)) throw new Error("That is no simulator.");
      return work(args);
    };

  readonly commands: Commands = {
    simulator_list: async () => listed((await ask("xcrun simctl list devices available -j\n")).toString()),
    simulator_show: this.on(({ udid, claude = false }: { udid: string; claude?: boolean }) => {
      if (claude) {
        this.claudes.add(udid);
        return this.show(udid);
      }
      this.front = udid;
      if (this.shell.window !== undefined) this.follow(this.shell.window);
      this.show(udid);
    }),
    simulator_rest: this.on(({ udid, claude = false }: { udid: string; claude?: boolean }) => {
      if (claude) this.claudes.delete(udid);
      else if (this.front === udid) this.front = undefined;
      const inView = this.front === udid && this.shell.window?.isVisible() && !this.shell.window.isMinimized();
      if (!inView && !this.claudes.has(udid)) this.rest(udid);
    }),
    simulator_leave: this.on(({ udid }) => this.close(udid)),
    simulator_watch: ({ ports }: { ports: number[] }) => this.watchCommands(ports.filter(Number.isInteger)),
    simulator_copy: this.on(async ({ udid, text }: { udid: string; text: string }) => {
      const TEXT = Buffer.from(String(text)).toString("base64");
      await ask(filled(copying, { UDID: udid, VERSION: versionOf(copySource), SOURCE: copySource, TEXT }));
    }),
    simulator_shut: this.on(({ udid }) => {
      this.leave(udid, { do: "shut" });
      this.say({ udid, state: "off" });
    }),
    simulator_order: this.on(({ udid, order }: { udid: string; order: SimulatorOrder }) => {
      const one = this.running.get(udid);
      if (one !== undefined) this.tell(one, order);
    }),
    simulator_save: this.on(({ udid, name }: { udid: string; name: string }) => this.save(udid, String(name))),
  };
}
