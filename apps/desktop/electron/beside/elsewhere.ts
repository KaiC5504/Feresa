import { connect, type Socket } from "node:net";
import { setTimeout as sleep } from "node:timers/promises";
import { app } from "electron";
import type { Area, Hole } from "../../src/browser/shell";
import { bringPages, stayBeside } from "../folders";
import type { KeptElsewhere } from "../kept";
import { nativeAs } from "../native";
import type { Commands, Shell } from "../shell";
import { type Key, press } from "./keys";
import { Line } from "./line";
import { type Call, type Given, PIPE, type Shows, type Switched } from "./said";
import { store } from "./stored";

interface Native {
  waitForExit(pid: number, atMostMs: number): Promise<boolean>;
  updatesPredecessorGone(): Promise<void>;
  letFront(pid: number): void;
}

const native = nativeAs<Native>();
/** The owner may type on in the older interface while this one starts; so often this one starts again with that. */
const STARTS_AGAIN = 3;
const LOADS_WITHIN = 8_000;
/** It saves its sign-ins and the pages' storage first. */
const ENDS_WITHIN = 8_000;
const GONE_WITHIN = 5_000;
const SETTLES_WITHIN = 3_000;

/** The web pages while they are still in the window from before the update, which lies over this one. */
export class Elsewhere {
  readonly since: number;
  /** What the interface goes on with, until it has asked for it. */
  private carried: string | undefined;
  private line: Line | undefined;
  private shows: Shows = { id: null, holes: [] };
  private pid: number | undefined;
  /** An older window of a build that cannot zoom takes areas this much larger. */
  private larger = 1;
  /** The pages it has told of. */
  private readonly known = new Set<string>();
  private loaded: (() => void) | undefined;
  private coming: Promise<void> | undefined;
  private isEnding = false;
  private readonly switched: Promise<void>;
  private isSwitched = () => {};
  /** The keys that went to the older interface after its end, one after the other. */
  private pressing: Promise<void>;

  /** `empty` is an address of the interface's own with nothing on it; `onHome` makes this window drive the pages. */
  constructor(
    private readonly shell: Shell,
    private readonly empty: string,
    private readonly onHome: () => void,
    kept?: KeptElsewhere,
  ) {
    this.since = kept?.since ?? Date.now();
    this.switched = new Promise((resolve) => {
      this.isSwitched = resolve;
    });
    this.pressing = this.switched;
    shell.beforeExit(() => this.end(false));
    if (kept === undefined) return;
    this.shows = kept.shows;
    if (kept.shows.id !== null) this.known.add(kept.shows.id);
    this.pid = kept.pid;
    this.listen(kept.socket as Socket);
    this.follow();
    this.isSwitched();
  }

  get isSettled() {
    return this.coming === undefined && this.line?.isSettled === true;
  }

  keep(): KeptElsewhere {
    return { since: this.since, socket: this.line!.socket, pid: this.pid!, shows: this.shows };
  }

  private listen(socket: Socket) {
    const line = new Line(socket, this.shell.life, (name, args) => this.hears(name, args));
    this.line = line;
    void line.closed.then(() => {
      if (this.isEnding || this.shell.life.isOver) return;
      // Its pages went with it, and open here anew.
      if (this.pid !== undefined) void this.come();
      else this.fail(new Error("it did not wait any longer"));
    });
  }

  private hears(name: string, args: never) {
    switch (name) {
      case "event": {
        const { event, payload } = args as { event: string; payload: unknown };
        if (event === "feresa://browser/state") this.known.add((payload as { id: string }).id);
        return this.shell.emit(event, payload);
      }
      case "focused":
        return this.shell.emit("feresa://pages/focused", (args as { is: boolean }).is);
      case "typed":
        this.pressing = this.pressing.then(() => press(this.shell.window!.webContents, [args as Key])).catch(() => {});
        return;
      case "close":
        return this.shell.window?.close();
    }
  }

  /** Before the interface loads, which goes on with what the older one keeps. */
  async begin(pipe: string) {
    const socket = connect(`${PIPE}${pipe}`);
    await new Promise<void>((resolve, reject) => {
      socket.once("connect", resolve);
      socket.once("error", reject);
    });
    this.listen(socket);
    await this.take(await this.line!.ask<Given>("given"));
  }

  private async take({ stored, carried }: Given) {
    await store(this.empty, stored);
    this.carried = carried;
  }

  /** This window is drawn, right behind the older one. */
  async takeOver() {
    const { shell } = this;
    for (let left = STARTS_AGAIN; ; left--) {
      const { shows } = this;
      const window = shell.handle;
      if (window === undefined) throw new Error("The new window is gone.");
      const switched = await this.line!.ask<Switched>("switch", { window, pid: process.pid, shows, isLast: left === 0 });
      if ("again" in switched) {
        await this.take(switched.again);
        await this.loadAgain();
        continue;
      }
      this.pid = switched.pid;
      stayBeside(shell.program.data);
      this.follow();
      if (this.shows !== shows) await this.show(this.shows);
      // Chromium crashes on text for a page that never had the focus. This gives it without bringing the window to the front.
      const { cursor } = switched;
      await shell.window?.webContents
        .executeJavaScript(`window.focus(); ${cursor === null ? "" : `feresaInterface.putCursor(${JSON.stringify(cursor)});`}`)
        .catch(() => {});
      if (switched.takesFocus && !shell.noFocus) shell.window?.focus();
      return this.isSwitched();
    }
  }

  private async loadAgain() {
    const loaded = new Promise<void>((resolve) => {
      this.loaded = resolve;
    });
    this.shows = { id: null, holes: [] };
    this.shell.window?.webContents.reload();
    await Promise.race([loaded, sleep(LOADS_WITHIN)]);
    this.loaded = undefined;
  }

  private follow() {
    const { shell } = this;
    const heard = shell.life.to(shell.window!);
    const tell = () => {
      if (shell.handle !== undefined) this.line?.tell("follow", { isSeen: shell.isSeen });
    };
    for (const change of ["move", "resize", "maximize", "unmaximize", "minimize", "restore", "show", "hide"] as const) heard.on(change as "move", tell);
    tell();
  }

  private async show(shows: Shows) {
    this.shows = shows;
    if (this.pid === undefined) return;
    const { larger } = this;
    const real = <T extends Area>(box: T): T => ({
      ...box,
      x: box.x * larger,
      y: box.y * larger,
      width: box.width * larger,
      height: box.height * larger,
      radius: box.radius * larger,
    });
    await this.line!.ask("shows", { ...shows, area: shows.area && real(shows.area), holes: shows.holes.map(real) });
  }

  private async zoomOlder(factor: number) {
    await this.switched;
    const call: Call = { method: "zoomWindow", args: [factor] };
    const larger = await this.line!.ask("call", call).then(() => 1, () => factor);
    if (larger === this.larger) return;
    this.larger = larger;
    await this.show(this.shows);
  }

  /** The next interface knows nothing of the pages there, so they come over first, with what they can hand over. */
  async interfaceGone() {
    if (this.pid === undefined) return;
    await this.show({ id: null, holes: [] }).catch(() => {});
    const settled = this.line!.ask("call", { method: "settle", args: [[...this.known]] }).catch(() => {});
    await Promise.race([settled, sleep(SETTLES_WITHIN)]);
    await this.come().catch((error: Error) => console.error(`the pages did not come over: ${error.message}`));
  }

  private async focus(id: string | null) {
    await this.switched;
    const { window, noFocus } = this.shell;
    const isInFront = window?.isFocused() === true;
    if (id !== null && isInFront) native.letFront(this.pid!);
    const { hadFocus } = await this.line!.ask<{ hadFocus: boolean }>("focus", { id, isInFront, pid: process.pid });
    if (id === null && hadFocus && !noFocus) window?.focus();
  }

  private async end(isReplaced: boolean) {
    this.isEnding = true;
    this.line?.tell("end", { isReplaced });
    await Promise.race([this.line?.closed, sleep(ENDS_WITHIN)]);
  }

  /** The older window goes, and this one drives the pages from here on. */
  private come(): Promise<void> {
    this.coming ??= (async () => {
      const { pid } = this;
      await this.end(true);
      if (pid !== undefined && !(await native.waitForExit(pid, GONE_WITHIN))) process.kill(pid);
      bringPages(this.shell.program.data);
      this.onHome();
      this.shell.emit("feresa://pages/home", null);
      await native.updatesPredecessorGone().catch(() => {});
    })();
    return this.coming;
  }

  readonly commands: Commands = {
    window_zoom: ({ factor }: { factor: number }) => {
      this.shell.zoom(factor);
      // The interface asks before it is drawn, and the older window lets go only after that.
      void this.zoomOlder(factor).catch(() => {});
    },
    pages_given: () => {
      const { carried } = this;
      this.carried = undefined;
      return { since: this.since, carried };
    },
    pages_show: ({ id, area, holes }: { id: string | null; area?: Area; holes: Hole[] }) => this.show({ id, area, holes }),
    pages_call: async (call: Call) => {
      await this.switched;
      return this.line!.ask("call", call);
    },
    pages_focus: ({ id }: { id: string | null }) => this.focus(id),
    pages_come_home: async () => {
      await this.switched;
      return this.come();
    },
  };

  /** The interface is on the screen. */
  isLoaded() {
    this.loaded?.();
  }

  /** A program that cannot go on beside the older one leaves everything to that. */
  fail(error: Error) {
    console.error(`cannot come beside the older window: ${error.message}`);
    this.isEnding = true;
    this.line?.socket.destroy();
    app.exit(1);
  }
}
