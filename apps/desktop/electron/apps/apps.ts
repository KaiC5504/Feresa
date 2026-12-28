import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { readdir, readFile } from "node:fs/promises";
import { basename, join } from "node:path";
import { type BrowserWindow, nativeImage } from "electron";
import { APPS } from "../../src/apps/kinds";
import type { AppAct, AppEnd, AppPicture, AppProject, AppStart, AppWindow } from "../../src/apps/shell";
import type { Hole, Rect } from "../../src/browser/shell";
import type { AppKind } from "../../src/protocol/AppKind";
import type { AppProgram } from "../../src/protocol/AppProgram";
import type { KeptApps, KeptAppWindow } from "../kept";
import { nativeAs } from "../native";
import type { Commands, Shell } from "../shell";

type Area = Rect & { radius: number };
type Found = { window: number; pid: number; from: number; title: string; class: string; program: string; x: number; y: number; width: number; height: number; isParked: boolean; isFramed: boolean };

interface Native {
  appWindows(pids: number[], owner: number): Promise<Found[]>;
  appHideNew(pids: number[], classes: string[], tabs: number[]): void;
  appKeepFront(isKept: boolean): void;
  appTake(window: number): Promise<void>;
  appRelease(windows: number[]): void;
  appLay(window: number, owner: number, area: Area, holes: Hole[]): void;
  appPark(window: number): void;
  appHasFront(window: number): boolean;
  appFront(window: number): void;
  appClose(window: number): void;
  appAnswers(window: number): Promise<boolean>;
  appHangs(window: number): Promise<boolean>;
  appEnd(windows: number[], pids: number[], ms: number): Promise<void>;
  appEndNow(windows: number[], pids: number[]): void;
  appPicture(window: number): Promise<{ width: number; height: number; pixels: Buffer }>;
  appAct(window: number, act: AppAct): Promise<void>;
}

const native = nativeAs<Native>();
/** While an app that has just started has no window in its tab yet. */
const LOOKS_SOON = 40;
const SOON_FOR = 20_000;
const LOOKS_EVERY = 400;
/** What still runs this long after its tab closed is ended, and what does not answer after it was asked to close. */
const CLOSES_WITHIN = 3_000;
const KEEPS_SAID = 20_000;
const DEEPEST = 3;
const SKIPPED = new Set(["node_modules", "target", "build", "dist", "addons"]);
const JPEG_QUALITY = 85;
const CLASSES = Object.values(APPS).map(({ windowClass }) => windowClass);

type AppRun = KeptApps["runs"][number];

/** The windows of other apps that are tabs. Each stays its app's own; Feresa keeps and places it. */
export class Apps {
  private programs: AppProgram[];
  private readonly runs: AppRun[];
  private windows: KeptAppWindow[];
  private shown: KeptApps["shown"];
  private lastRun: number;
  private soonUntil = 0;
  private isLooking = false;
  private looksAgain: (() => void) | undefined;
  private followed: BrowserWindow | undefined;
  private told = "";
  private readonly taken = new Set<number>();
  private readonly taking = new Set<number>();
  private readonly asked = new Set<number>();
  /** Those that do not answer, which leave the tab: they would neither move nor change with it. */
  private readonly hanging = new Set<number>();
  /** Where a window was that did not stay in its place after it was put back. */
  private readonly settled = new Map<number, string>();

  constructor(
    private readonly shell: Shell,
    kept?: KeptApps,
  ) {
    this.programs = kept?.programs ?? [];
    this.runs = kept?.runs ?? [];
    this.windows = kept?.windows ?? [];
    for (const { window } of this.windows) this.taken.add(window);
    this.shown = kept?.shown;
    this.lastRun = kept?.lastRun ?? 0;
    for (const run of this.runs) this.hear(run);
    shell.beforeExit(() => this.end());
    this.hideNew();
    // The program before this one let Windows draw them again as it ended.
    this.parkOthers();
    this.lay();
    this.lookAgain();
  }

  keep(): KeptApps {
    return { programs: this.programs, runs: this.runs, windows: this.windows, shown: this.shown, lastRun: this.lastRun };
  }

  readonly commands: Commands = {
    app_follow: ({ programs }: { programs: AppProgram[] }) => {
      const isNew = programs.some(({ pid }) => !this.programs.some((one) => one.pid === pid));
      this.programs = programs;
      this.hideNew();
      if (isNew) {
        // A core that has just begun can first tell of none, and Windows then draws them again.
        this.parkOthers();
        this.lookSoon();
      } else this.lookAgain();
      // An interface that has just begun knows of none.
      this.told = "";
      this.tell();
    },
    app_exists: ({ program }: { program: string }) => existsSync(program),
    app_projects: ({ app, folder }: { app: AppKind; folder: string }) => projectsIn(app, String(folder), DEEPEST),
    app_start: (start: AppStart) => this.start(start),
    app_show: ({ id, area, holes }: { id: string | null; area?: Area; holes?: Hole[] }) => this.show(id, area, holes ?? []),
    app_focus: ({ id }: { id: string }) => {
      if (!this.shell.noFocus) native.appFront(this.named(id).window);
    },
    app_look: ({ id, longest }: { id: string; longest: number }) => this.look(id, longest),
    app_act: ({ id, act }: { id: string; act: AppAct }) => native.appAct(this.named(id).window, act),
    app_said: ({ session }: { session: string }) => {
      const its = this.runs.filter((run) => run.session === session);
      const said = its.map((run) => run.said).join("");
      for (const run of its) run.said = "";
      return said;
    },
    app_close: ({ id }: { id: string }) => {
      const { window, pid, run } = this.named(id);
      native.appClose(window);
      if (run === undefined) return;
      this.shell.life.after(CLOSES_WITHIN, async () => {
        if (this.windows.some((one) => one.window === window) && !(await native.appAnswers(window))) await native.appEnd([], [pid], 0);
      });
    },
    app_stop: ({ id }: { id: string }) => native.appEnd([], [this.named(id).pid], 0),
    app_leave: ({ session }: { session: string }) => {
      for (const run of this.runs) {
        if (run.session !== session) continue;
        const { windows, pids } = this.of(run);
        void native.appEnd(windows, pids, CLOSES_WITHIN);
      }
    },
  };

  private get owner(): number {
    const window = this.shell.window;
    if (window === undefined || window.isDestroyed()) return 0;
    this.follow(window);
    return Number(window.getNativeWindowHandle().readBigInt64LE());
  }

  /** The windows of other programs do not go along with Feresa's. */
  private follow(window: BrowserWindow) {
    if (this.followed === window) return;
    this.followed = window;
    const heard = this.shell.life.to(window);
    const lay = () => this.lay();
    heard.on("move", lay);
    heard.on("resize", lay);
    heard.on("restore", lay);
    heard.on("minimize", () => this.parkShown());
    heard.on("show", lay);
    heard.on("hide", () => this.parkShown());
  }

  private named(id: string): KeptAppWindow {
    const one = this.windows.find(({ window }) => String(window) === id);
    if (one === undefined) throw new Error("That window is closed.");
    return one;
  }

  private start({ session, app, program, folder, editor, args, size }: AppStart): number {
    const { name, projectFile, isProgram, quiet, run: argsFor } = APPS[app];
    if (!isProgram(program) || !existsSync(program)) throw new Error(`${program} is not ${name}'s program.`);
    if (!existsSync(join(folder, projectFile))) throw new Error(`There is no ${projectFile} in ${folder}.`);
    const own = existsSync(quiet(program)) ? quiet(program) : program;
    if (this.shell.window?.isFocused()) {
      native.appKeepFront(true);
      this.shell.life.after(SOON_FOR, () => native.appKeepFront(false));
    }
    const child = spawn(own, [...argsFor(folder, editor, size), ...args], { cwd: folder, windowsHide: true, stdio: ["ignore", "pipe", "pipe"] });
    const run: AppRun = { number: ++this.lastRun, session, app, child, said: "", tail: "" };
    this.runs.push(run);
    this.hear(run);
    this.hideNew();
    this.lookSoon();
    return run.number;
  }

  /** An app shows its window long before it answers and can be taken in. */
  private hideNew() {
    native.appHideNew(this.started, CLASSES, [...this.taken]);
  }

  private get started(): number[] {
    return [...this.runs.flatMap(({ child }) => child.pid ?? []), ...this.programs.map(({ pid }) => pid)];
  }

  private hear(run: AppRun) {
    const life = this.shell.life.part();
    const take = (chunk: Buffer) => {
      run.said = (run.said + chunk).slice(-KEEPS_SAID);
      run.tail = (run.tail + chunk).slice(-KEEPS_SAID);
    };
    life.to(run.child.stdout).on("data", take);
    life.to(run.child.stderr).on("data", take);
    const heard = life.to(run.child);
    const ended = (code: number | null) => {
      const at = this.runs.indexOf(run);
      if (at < 0) return;
      this.runs.splice(at, 1);
      this.hideNew();
      life.end();
      const end: AppEnd = { session: run.session, run: run.number, code, said: run.tail };
      this.shell.emit("feresa://app/ended", end);
      void this.find();
    };
    heard.on("error", (error: Error) => {
      run.tail += error.message;
      ended(null);
    });
    heard.on("close", ended);
  }

  /** All of a run, with the game that its editor plays in a program of its own. */
  private of(run: AppRun) {
    const its = this.windows.filter((one) => one.run === run.number);
    const { pid } = run.child;
    return { windows: its.map(({ window }) => window), pids: [...new Set([...(pid === undefined ? [] : [pid]), ...its.map((one) => one.pid)])] };
  }

  /** What a command runs outlives this window; a kept one would go with it. */
  private end() {
    native.appKeepFront(false);
    native.appHideNew([], [], []);
    // One that was only just taken in is not among the windows yet.
    const others = [...this.taken].filter((window) => !this.windows.some((one) => one.window === window && one.run !== undefined));
    if (others.length > 0) native.appRelease(others);
    const own = this.runs.map((run) => this.of(run));
    if (own.length > 0) native.appEndNow(own.flatMap(({ windows }) => windows), own.flatMap(({ pids }) => pids));
  }

  private lookSoon() {
    this.soonUntil = Date.now() + SOON_FOR;
    this.lookAgain();
  }

  private lookAgain() {
    this.looksAgain?.();
    this.looksAgain = undefined;
    if (this.programs.length + this.runs.length + this.windows.length === 0) return;
    this.looksAgain = this.shell.life.after(Date.now() < this.soonUntil ? LOOKS_SOON : LOOKS_EVERY, () => void this.find());
  }

  /** Takes the windows that are new, and forgets those that are gone. */
  private async find() {
    if (this.isLooking) return;
    this.isLooking = true;
    try {
      const { owner } = this;
      if (owner === 0) return;
      const found = await native.appWindows(this.started, owner);
      if (this.shell.life.isOver) return;
      const next: KeptAppWindow[] = [];
      for (const one of found) {
        const { window, pid, from, title, class: kind, program } = one;
        const run = this.runs.find(({ child }) => child.pid === from);
        const by = this.programs.find(({ pid }) => pid === from);
        const app = run?.app ?? by?.app;
        const session = run?.session ?? by?.session_id;
        if (app === undefined || session === undefined || kind !== APPS[app].windowClass) continue;
        if (!this.taken.has(window)) {
          void this.take(window, run === undefined);
          continue;
        }
        void this.ask(window);
        this.putBack(one);
        const command = run === undefined && by !== undefined ? { thread: by.thread_id, what: by.what } : undefined;
        next.push({ window, pid, app, session, title, program, run: run?.number, command });
      }
      // In the order they came.
      const order = (one: KeptAppWindow) => {
        const at = this.windows.findIndex(({ window }) => window === one.window);
        return at < 0 ? this.windows.length : at;
      };
      this.windows = next.sort((a, b) => order(a) - order(b));
      for (const window of [...this.taken]) {
        if (found.some((one) => one.window === window)) continue;
        this.taken.delete(window);
        this.settled.delete(window);
        this.hanging.delete(window);
      }
      this.tell();
    } catch (error) {
      console.error("the apps' windows were not found", error);
    } finally {
      this.isLooking = false;
      this.lookAgain();
    }
  }

  /** Not waited for: an app that is starting answers late, and others go on meanwhile. */
  private async take(window: number, isOthers: boolean) {
    if (this.taking.has(window)) return;
    this.taking.add(window);
    try {
      await native.appTake(window);
      native.appKeepFront(false);
      if (!this.shell.life.isOver) {
        this.taken.add(window);
        this.lookSoon();
      } else if (isOthers) native.appRelease([window]);
    } catch (error) {
      console.error("an app's window was not taken in", error);
    } finally {
      this.taking.delete(window);
    }
  }

  private async ask(window: number) {
    if (this.asked.has(window)) return;
    this.asked.add(window);
    const hangs = await native.appHangs(window).catch(() => false);
    this.asked.delete(window);
    if (this.shell.life.isOver || !this.taken.has(window) || hangs === this.hanging.has(window)) return;
    if (hangs) {
      this.hanging.add(window);
      native.appPark(window);
    } else this.hanging.delete(window);
    this.tell();
  }

  /** A game can move, size or frame its window by itself, which would then stand somewhere on the owner's screen. */
  private putBack({ window, x, y, width, height, isParked, isFramed }: Found) {
    const area = this.isInPlace(window) ? this.shown?.area : undefined;
    const isThere = area === undefined ? isParked : x === area.x && y === area.y && width === area.width && height === area.height;
    if (isThere && !isFramed) return void this.settled.delete(window);
    // One that will not have it, such as a game with a smallest size, is not pulled about for ever.
    const now = JSON.stringify([area, x, y, width, height, isParked, isFramed]);
    if (this.settled.get(window) === now) return;
    this.settled.set(window, now);
    if (isFramed) void native.appTake(window).then(() => this.lay(), () => {});
    else if (area === undefined) native.appPark(window);
    else this.lay();
  }

  private tell() {
    const all = this.windows.map(({ window, app, session, title, program, command }): AppWindow => ({ id: String(window), app, session, title, program, command, hangs: this.hanging.has(window) }));
    const said = JSON.stringify(all);
    if (said === this.told) return;
    this.told = said;
    this.shell.emit("feresa://app/windows", all);
  }

  /** Whether the one it takes out of view had the keyboard. */
  private show(id: string | null, area: Area | undefined, holes: Hole[]): boolean {
    let hadKeyboard = false;
    const before = this.shown;
    this.shown = id === null || area === undefined ? undefined : { id: String(this.named(id).window), area, holes };
    if (before !== undefined && before.id !== this.shown?.id && this.windows.some(({ window }) => String(window) === before.id)) {
      hadKeyboard = native.appHasFront(Number(before.id));
      native.appPark(Number(before.id));
    }
    this.lay();
    return hadKeyboard;
  }

  private get isLaid(): boolean {
    const window = this.shell.window;
    return this.shown !== undefined && !this.hanging.has(Number(this.shown.id)) && window !== undefined && !window.isDestroyed() && window.isVisible() && !window.isMinimized();
  }

  private parkShown() {
    if (this.shown !== undefined) native.appPark(Number(this.shown.id));
  }

  private parkOthers() {
    for (const { window } of this.windows) if (!this.isInPlace(window)) native.appPark(window);
  }

  private isInPlace(window: number): boolean {
    return this.isLaid && this.shown?.id === String(window);
  }

  private lay() {
    if (this.shown === undefined || !this.isLaid) return;
    native.appLay(Number(this.shown.id), this.owner, this.shown.area, this.shown.holes);
  }

  private async look(id: string, longest: number): Promise<AppPicture> {
    const { width, height, pixels } = await native.appPicture(this.named(id).window);
    const scale = Math.min(1, longest / Math.max(width, height));
    const size = { width: Math.max(1, Math.round(width * scale)), height: Math.max(1, Math.round(height * scale)) };
    const image = nativeImage.createFromBitmap(pixels, { width, height });
    const jpeg = (scale === 1 ? image : image.resize({ ...size, quality: "good" })).toJPEG(JPEG_QUALITY);
    return { src: `data:image/jpeg;base64,${jpeg.toString("base64")}`, ...size, full: { width, height } };
  }
}

/** The projects of an app in a folder, the nearest first. */
async function projectsIn(app: AppKind, folder: string, deep: number): Promise<AppProject[]> {
  const { projectFile, projectName } = APPS[app];
  const entries = await readdir(folder, { withFileTypes: true }).catch(() => []);
  if (entries.some((entry) => entry.isFile() && entry.name === projectFile)) {
    const file = await readFile(join(folder, projectFile), "utf8").catch(() => "");
    return [{ folder, name: projectName(file) ?? basename(folder) }];
  }
  if (deep === 0) return [];
  const within = entries.filter((entry) => entry.isDirectory() && !entry.name.startsWith(".") && !SKIPPED.has(entry.name));
  return (await Promise.all(within.map(({ name }) => projectsIn(app, join(folder, name), deep - 1)))).flat();
}
