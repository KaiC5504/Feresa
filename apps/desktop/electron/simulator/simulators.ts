import { spawn } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import type { BrowserWindow } from "electron";
import type { Simulator, SimulatorOrder, SimulatorState } from "../../src/simulator/shell";
import type { KeptSimulators, Simulating, Ssh } from "../kept";
import { Life } from "../life";
import { savePicture } from "../pictures";
import type { Commands, Shell } from "../shell";
import { PartReader } from "./parts";
import copySource from "./copy.m?raw";
import copying from "./copy.sh?raw";
import finishing from "./finish.sh?raw";
import script from "./run.sh?raw";
import source from "./simulator.m?raw";
import users from "./users.sh?raw";
import watching from "./watch.sh?raw";

const HOST = "mac";
const SSH = ["-o", "BatchMode=yes", "-o", "ConnectTimeout=10", "-o", "ServerAliveInterval=10", "-o", "ServerAliveCountMax=3", HOST];
const UNREACHED = 255;
/** A Mac asleep wakes from being asked, within a minute. */
const TRIES = 5;
const LONGEST = 1600;
const HERE_EVERY = 20_000;
const RESTS_FOR = 30 * 60_000;
/** A quick follow-up does not wait for it to start again. */
const FINISHED_FOR = 5 * 60_000;
const FINISHED = "Claude finished with it five minutes ago.";
/** A script connects several times, and the next one may come soon. */
const WATCHES_ON = 30_000;
const WATCHES_AGAIN = 5_000;
const versionOf = (source: string) => createHash("sha256").update(source).digest("hex").slice(0, 12);
const VERSION = versionOf(source);

type Running = Pick<Simulating, "ssh" | "tries" | "token" | "begun" | "resting" | "leaving" | "restsUntil" | "said"> & { reader: PartReader; rests?: () => void };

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

/** Told the exit code, 255 also when there is no ssh to start. */
function whenEnded(ssh: Ssh, life: Life, done: (code: number) => void) {
  const heard = life.to(ssh);
  let isTold = false;
  const tell = (code: number) => {
    if (!isTold) done(code);
    isTold = true;
  };
  heard.on("error", () => tell(UNREACHED));
  heard.on("close", (code) => tell(code ?? UNREACHED));
}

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
    const code = await new Promise<number>((done) => whenEnded(ssh, new Life(), done));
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
  private readonly claudes: Set<string>;
  /** Those Claude has finished with, until they are shut down. */
  private readonly finished = new Map<string, { until: number; stop(): void }>();
  /** Those the Mac is asked to shut down now, which can end their connection before it answers. */
  private readonly asked = new Set<string>();
  /** The commands' connections to the Mac, by this PC's port, and the simulators each was seen to use. */
  private readonly commandsUse: Map<number, Set<string>>;
  /** All that the watch has said, which it says once: also of a port the core has not told of yet, or tells of again. */
  private readonly watched: Map<number, Set<string>>;
  private watch: { ssh: Ssh; rest: string } | undefined;
  private watchEnds: (() => void) | undefined;
  private followed: BrowserWindow | undefined;

  constructor(
    private readonly shell: Shell,
    kept?: KeptSimulators,
  ) {
    this.front = kept?.front;
    this.claudes = new Set(kept?.claudes);
    this.commandsUse = new Map(kept?.commandsUse);
    this.watched = new Map(kept?.watched);
    for (const [udid, { rest, words, restsUntil, ...one }] of kept?.running ?? []) {
      this.attend(udid, { ...one, restsUntil: undefined, reader: this.reader(udid, { rest, words, begun: one.begun }) });
      if (restsUntil !== undefined) this.restFor(udid, restsUntil - Date.now());
    }
    for (const [udid, until] of kept?.finished ?? []) this.shutIn(udid, until - Date.now());
    if (kept?.watch !== undefined) this.hearWatch(kept.watch);
    if (kept?.isFollowed && shell.window !== undefined) this.follow(shell.window);
    if (kept !== undefined) this.watchOrNot();
    shell.life.every(HERE_EVERY, () => this.running.forEach((one) => this.tell(one, { do: "here" })));
    shell.beforeExit(() => {
      this.watch?.ssh.kill();
      for (const udid of [...this.running.keys()]) this.leave(udid, this.isUsed(udid) ? { do: "keep" } : undefined);
    });
  }

  keep(): KeptSimulators {
    const running = [...this.running].map(([udid, { reader, rests: _, ...one }]): [string, Simulating] => [udid, { ...one, rest: reader.rest, words: reader.words }]);
    const { front, claudes, commandsUse, watched, watch, followed } = this;
    const finished = new Map([...this.finished].map(([udid, { until }]) => [udid, until]));
    return { running: new Map(running), front, claudes, finished, commandsUse, watched, watch, isFollowed: followed !== undefined };
  }

  private say(state: SimulatorState) {
    this.shell.emit("feresa://simulator/state", state);
  }

  private tell({ ssh, begun }: Running, order: object) {
    if (begun && ssh.stdin.writable) ssh.stdin.write(`${JSON.stringify(order)}\n`);
  }

  private start(udid: string, tries = 1, before?: Running) {
    if (tries === 1) this.say({ udid, state: "starting", step: "reaching" });
    const ssh = connect("sim");
    const token = randomUUID();
    const { resting = false, leaving = false, restsUntil, rests } = before ?? {};
    this.attend(udid, { ssh, tries, token, begun: false, resting, leaving, restsUntil, said: "", reader: this.reader(udid), ...(rests === undefined ? {} : { rests }) });
    ssh.stdin.write(filled(script, { UDID: udid, VERSION, TOKEN: token, LONGEST: String(LONGEST), SOURCE: source }));
  }

  private reader(udid: string, from?: ConstructorParameters<typeof PartReader>[1]) {
    return new PartReader(
      {
        step: (step) => this.say({ udid, state: "starting", step }),
        begin: () => {
          const one = this.running.get(udid)!;
          one.begun = true;
          this.say({ udid, state: "running" });
          if (one.resting) this.tell(one, { do: "rest" });
        },
        part: (part) => this.shell.emit("feresa://simulator/part", { udid, ...part }),
      },
      from,
    );
  }

  private attend(udid: string, one: Running) {
    this.running.set(udid, one);
    const { ssh, reader } = one;
    const life = this.shell.life.part();
    // One left and shown again at once has another connection by now.
    const isIt = () => this.running.get(udid) === one;
    life.to(ssh.stdout).on("data", (chunk: Buffer) => isIt() && reader.push(chunk));
    life.to(ssh.stderr).on("data", (chunk: Buffer) => (one.said = (one.said + chunk).slice(-4_000)));
    whenEnded(ssh, life, (code) => {
      life.end();
      if (!isIt()) return;
      const { begun, said, tries } = one;
      const asleep = !begun && code === UNREACHED && /timed out|reset|closed/i.test(said);
      if (asleep && tries < TRIES) return this.start(udid, tries + 1, one);
      const why = code === 0 && this.asked.has(udid) ? FINISHED : code === UNREACHED ? (begun ? "The Mac went out of reach." : unreached(said)) : lines(said) || lines(reader.words) || "The simulator was shut down on the Mac.";
      one.rests?.();
      this.running.delete(udid);
      this.say({ udid, state: "off", why });
    });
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
    this.watchOrNot();
  }

  private watchOrNot() {
    this.watchEnds?.();
    if (this.commandsUse.size > 0) this.startWatch();
    else if (this.watch !== undefined) this.watchEnds = this.shell.life.after(WATCHES_ON, () => this.watch?.ssh.kill());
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
    this.hearWatch({ ssh, rest: "" });
    ssh.stderr.resume();
    ssh.stdin.end(filled(watching, { USERS: users }));
  }

  private hearWatch(watch: NonNullable<KeptSimulators["watch"]>) {
    this.watch = watch;
    const { ssh } = watch;
    const life = this.shell.life.part();
    life.to(ssh.stdout).on("data", (chunk: Buffer) => {
      const said = (watch.rest + chunk).split("\n");
      watch.rest = said.pop()!;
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
    whenEnded(ssh, life, () => {
      life.end();
      this.watch = undefined;
      this.watched.clear();
      if (this.commandsUse.size > 0) this.watchEnds = this.shell.life.after(WATCHES_AGAIN, () => this.startWatch());
    });
  }

  private show(udid: string) {
    const one = this.running.get(udid);
    if (one === undefined) return this.start(udid);
    one.rests?.();
    one.restsUntil = undefined;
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
    const heard = this.shell.life.to(window);
    for (const event of ["hide", "minimize"] as const) heard.on(event as "hide", away);
    for (const event of ["show", "restore"] as const) heard.on(event as "show", back);
  }

  private rest(udid: string) {
    const one = this.running.get(udid);
    if (one === undefined || one.resting) return;
    one.resting = true;
    this.tell(one, { do: "rest" });
    this.restFor(udid, RESTS_FOR);
  }

  private restFor(udid: string, ms: number) {
    const one = this.running.get(udid);
    if (one === undefined) return;
    one.restsUntil = Date.now() + ms;
    one.rests = this.shell.life.after(Math.max(0, ms), () => {
      if (this.isUsed(udid)) return this.restFor(udid, RESTS_FOR);
      this.leave(udid);
      this.say({ udid, state: "off", why: "It was out of view for 30 minutes." });
    });
  }

  /** Claude has finished with it, or not after all. */
  private finish(udid: string, isFinished: boolean) {
    this.finished.get(udid)?.stop();
    this.finished.delete(udid);
    if (isFinished) this.shutIn(udid, FINISHED_FOR);
  }

  private shutIn(udid: string, ms: number) {
    const stop = this.shell.life.after(Math.max(0, ms), () => void this.shutFinished(udid));
    this.finished.set(udid, { until: Date.now() + ms, stop });
  }

  private async shutFinished(udid: string) {
    const count = this.finished.get(udid);
    const one = this.running.get(udid);
    this.asked.add(udid);
    const said = this.isUsed(udid) ? "used" : await ask(filled(finishing, { USERS: users, UDID: udid, TOKEN: one?.token ?? randomUUID() })).then((out) => lines(out.toString()), () => undefined);
    this.asked.delete(udid);
    const now = this.running.get(udid);
    if (said === "off" && (now === undefined || now === one)) {
      this.finish(udid, false);
      this.leave(udid);
      return this.say({ udid, state: "off", isShut: true, why: FINISHED });
    }
    if (this.finished.get(udid) !== count) return;
    // Without a connection to it, asking again would only wake a Mac that sleeps.
    this.finish(udid, said === "used" || one !== undefined);
  }

  /** Its tab is closed. A command that uses it has it until it ends, and a follow-up may come for one Claude used. */
  private close(udid: string) {
    const one = this.running.get(udid);
    this.claudes.delete(udid);
    if (this.finished.has(udid)) return this.rest(udid);
    if (one === undefined || !this.isUsed(udid)) return this.leave(udid);
    this.rest(udid);
    one.leaving = true;
  }

  private leave(udid: string, last?: object) {
    const one = this.running.get(udid);
    if (one === undefined) return;
    this.running.delete(udid);
    one.rests?.();
    // Told before the program has begun, it waits in the connection for it.
    one.ssh.stdin.end(last === undefined ? undefined : `${JSON.stringify(last)}\n`);
  }

  private async save(udid: string, name: string) {
    // simctl writes a picture only to a file.
    const picture = await ask(`f=$(mktemp); xcrun simctl io ${udid} screenshot --type=png "$f" > /dev/null 2>&1; cat "$f"; rm -f "$f"\n`);
    if (picture.length === 0) throw new Error("The simulator gave no picture.");
    return savePicture(name, picture);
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
      if (!(this.front === udid && this.shell.isSeen) && !this.claudes.has(udid)) this.rest(udid);
    }),
    simulator_finish: this.on(({ udid, isFinished }: { udid: string; isFinished: boolean }) => this.finish(udid, isFinished)),
    simulator_leave: this.on(({ udid }) => this.close(udid)),
    simulator_watch: ({ ports }: { ports: number[] }) => this.watchCommands(ports.filter(Number.isInteger)),
    simulator_copy: this.on(async ({ udid, text }: { udid: string; text: string }) => {
      const TEXT = Buffer.from(String(text)).toString("base64");
      await ask(filled(copying, { UDID: udid, VERSION: versionOf(copySource), SOURCE: copySource, TEXT }));
    }),
    simulator_shut: this.on(({ udid }) => {
      this.finish(udid, false);
      this.leave(udid, { do: "shut" });
      this.say({ udid, state: "off", isShut: true });
    }),
    simulator_order: this.on(({ udid, order }: { udid: string; order: SimulatorOrder }) => {
      const one = this.running.get(udid);
      if (one !== undefined) this.tell(one, order);
      // Whoever still uses it by hand is not cut off.
      if (this.finished.has(udid)) this.finish(udid, true);
    }),
    simulator_save: this.on(({ udid, name }: { udid: string; name: string }) => this.save(udid, String(name))),
  };
}
