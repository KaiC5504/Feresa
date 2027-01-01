import type { BrowserWindow } from "electron";
import type { Held, KeptShell, Program, Starter, Told } from "./kept";
import type { Life } from "./life";
import { native } from "./native";

const env = (name: string) => process.env[name] || undefined;

/** Where the interface is served from. */
export const ORIGIN = "feresa://app";

/** The interface calls these by name. What one throws reaches it as plain text. */
export type Commands = Record<string, (args: never) => unknown>;

/** What every part of the window's program shares. */
export class Shell {
  readonly program: Program = native.program();
  /** For tests on a PC in use: the window never comes to the front. */
  readonly noFocus = env("FERESA_NO_FOCUS") === "1";
  /** It lies beyond every screen too, and no notification shows or sounds. */
  readonly offScreen = this.noFocus && env("FERESA_OFF_SCREEN") === "1";
  /** One that takes over stands where the older window did. A test asks for that by itself, and still gets no focus. */
  readonly takesPlace = !this.noFocus || (this.program.dev && env("FERESA_TAKE_PLACE") === "1");
  window: BrowserWindow | undefined;
  /** An update has started the window that goes on from this one. */
  isReplaced = false;
  /** Hears all that the interface is told, for another window that shows it. */
  overheard: ((event: string, payload: unknown) => void) | undefined;
  /** What the interface is to hear once it listens, while an update puts the next one in its place. */
  private held: Held | undefined;
  private readonly heard = new Map<string, ((payload: never) => void)[]>();
  private readonly last: (() => unknown)[] = [];

  constructor(
    readonly life: Life,
    readonly starter: Starter,
    kept?: KeptShell,
  ) {
    this.window = kept?.window;
    this.held = kept?.held;
    native.listen((told) => starter.heard(told));
  }

  keep(): KeptShell {
    return { window: this.window, held: this.held };
  }

  /** The window's handle in Windows, while it is there. */
  get handle(): number | undefined {
    const { window } = this;
    return window === undefined || window.isDestroyed() ? undefined : Number(window.getNativeWindowHandle().readBigInt64LE());
  }

  /** Chromium zooms the web pages along, so whoever has them gives them their own zoom back. */
  zoom(factor: number) {
    this.window?.webContents.setZoomFactor(Math.min(3, Math.max(0.5, factor)));
  }

  get isSeen(): boolean {
    const { window } = this;
    return window !== undefined && !window.isDestroyed() && window.isVisible() && !window.isMinimized();
  }

  /** What a native module tells, also that of a program from before this one. */
  hears({ event, payload }: Told) {
    const handlers = this.heard.get(event);
    if (handlers === undefined) this.emit(event, payload);
    else for (const handler of handlers) handler(payload as never);
  }

  /** To the interface. What this program still finishes after its end is told by the one in its place. */
  emit(event: string, payload: unknown) {
    if (this.life.isOver) this.starter.emit(event, payload);
    else this.tell(event, payload);
  }

  tell(event: string, payload: unknown) {
    this.overheard?.(event, payload);
    if (this.held !== undefined) return void this.held.told.push([event, payload]);
    if (this.window !== undefined && !this.window.isDestroyed()) this.window.webContents.send("event", event, payload);
  }

  hold() {
    if (this.held !== undefined) return;
    let end = () => {};
    const over = new Promise<void>((resolve) => {
      end = resolve;
    });
    this.held = { told: [], over, end };
  }

  release() {
    const { held } = this;
    this.held = undefined;
    for (const [event, payload] of held?.told ?? []) this.emit(event, payload);
    held?.end();
  }

  /** Once there is an interface that listens. */
  listens = () => this.held?.over;

  /** Takes an event of the native module, which otherwise goes to the interface as it is. */
  on<T>(event: string, handler: (payload: T) => void) {
    this.heard.set(event, [...(this.heard.get(event) ?? []), handler]);
  }

  /** Done before the program ends, which waits for it a while. */
  beforeExit(work: () => unknown) {
    this.last.push(work);
  }

  async finish() {
    await Promise.allSettled(this.last.map(async (work) => work()));
  }
}
