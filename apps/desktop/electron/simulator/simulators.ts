import { type ChildProcessByStdio, spawn } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import { writeFile } from "node:fs/promises";
import { join } from "node:path";
import type { Readable, Writable } from "node:stream";
import { app, type BrowserWindow } from "electron";
import type { Simulator, SimulatorOrder, SimulatorState } from "../../src/simulator/shell";
import type { Commands, Shell } from "../shell";
import { PartReader } from "./parts";
import script from "./run.sh?raw";
import source from "./simulator.m?raw";

const HOST = "mac";
const SSH = ["-o", "BatchMode=yes", "-o", "ConnectTimeout=10", "-o", "ServerAliveInterval=10", "-o", "ServerAliveCountMax=3", HOST];
const UNREACHED = 255;
/** A Mac asleep wakes from being asked, within a minute. */
const TRIES = 5;
const LONGEST = 1600;
const HERE_EVERY = 20_000;
const RESTS_FOR = 30 * 60_000;
const VERSION = createHash("sha256").update(source).digest("hex").slice(0, 12);

type Ssh = ChildProcessByStdio<Writable, Readable, Readable>;
type Running = { ssh?: Ssh; begun: boolean; resting: boolean; ended: boolean; rests?: NodeJS.Timeout };

const isUdid = (udid: unknown): udid is string => typeof udid === "string" && /^[0-9A-F-]{36}$/.test(udid);
const lines = (text: string) => text.replace(/\r/g, "").trim();

function connect(kind: "sim" | "plain"): Ssh {
  const ssh = spawn("ssh", [...SSH, `~/.mac-dev/bin/mac-run ${kind}`], { windowsHide: true, stdio: ["pipe", "pipe", "pipe"] });
  // It can go while something is being written to it; that it went is told by its end.
  ssh.stdin.on("error", () => {});
  return ssh;
}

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
  private followed: BrowserWindow | undefined;

  constructor(private readonly shell: Shell) {
    setInterval(() => this.running.forEach((one) => this.tell(one, { do: "here" })), HERE_EVERY);
    shell.beforeExit(() => [...this.running.keys()].forEach((udid) => this.leave(udid)));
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
      const filled = { UDID: udid, VERSION, TOKEN: randomUUID(), LONGEST: String(LONGEST), SOURCE: source };
      ssh.stdin.write(script.replace(/\r/g, "").replace(/__([A-Z]+)__/g, (_, name: keyof typeof filled) => filled[name].replace(/\r/g, "")));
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

  private show(udid: string) {
    const one = this.running.get(udid);
    if (one === undefined) {
      const fresh: Running = { begun: false, resting: false, ended: false };
      this.running.set(udid, fresh);
      void this.start(udid, fresh);
      return;
    }
    clearTimeout(one.rests);
    one.resting = false;
    this.tell(one, { do: "show" });
    if (one.begun) this.say({ udid, state: "running" });
  }

  /** Hidden or minimized, the window shows no simulator either. */
  private follow(window: BrowserWindow) {
    if (this.followed === window) return;
    this.followed = window;
    const away = () => this.front !== undefined && this.rest(this.front);
    const back = () => this.front !== undefined && this.running.has(this.front) && this.show(this.front);
    for (const event of ["hide", "minimize"] as const) window.on(event as "hide", away);
    for (const event of ["show", "restore"] as const) window.on(event as "show", back);
  }

  private rest(udid: string) {
    const one = this.running.get(udid);
    if (one === undefined || one.resting) return;
    one.resting = true;
    this.tell(one, { do: "rest" });
    one.rests = setTimeout(() => {
      this.leave(udid);
      this.say({ udid, state: "off", why: "It was out of view for 30 minutes." });
    }, RESTS_FOR);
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
    simulator_show: this.on(({ udid }) => {
      this.front = udid;
      if (this.shell.window !== undefined) this.follow(this.shell.window);
      this.show(udid);
    }),
    simulator_rest: this.on(({ udid }) => {
      if (this.front === udid) this.front = undefined;
      this.rest(udid);
    }),
    simulator_leave: this.on(({ udid }) => this.leave(udid)),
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
