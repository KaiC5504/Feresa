import type { BrowserWindow } from "electron";
import { native, type Program } from "./native";

const env = (name: string) => process.env[name] || undefined;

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
  private readonly heard = new Map<string, ((payload: never) => void)[]>();
  private readonly last: (() => unknown)[] = [];

  constructor() {
    native.listen(({ event, payload }) => {
      const handlers = this.heard.get(event);
      if (handlers === undefined) this.emit(event, payload);
      else for (const handler of handlers) handler(payload as never);
    });
  }

  /** To the interface. */
  emit(event: string, payload: unknown) {
    if (this.window !== undefined && !this.window.isDestroyed()) this.window.webContents.send("event", event, payload);
  }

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
