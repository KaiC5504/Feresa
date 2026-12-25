import type { WebContents } from "electron";
import type { Life } from "./life";

export type Told = (method: string, params: never, session: string | undefined) => void;

type Params = Record<string, unknown>;

/** Of numbers the largest, as nobody may lose what it asked to keep. */
function together(all: Params[]): Params {
  const one: Params = {};
  for (const params of all)
    for (const [name, value] of Object.entries(params)) {
      const known = one[name];
      one[name] = typeof value === "number" && typeof known === "number" ? Math.max(value, known) : value;
    }
  return one;
}

/** A page's line to the DevTools protocol. Chromium gives us one a page, so whoever needs it shares it. */
export class Cdp {
  /** The sessions of the page's frames that run in processes of their own. */
  readonly frames: Set<string>;
  private holders = 0;
  /** What is on, each with what its users asked for. */
  private readonly uses = new Map<string, Params[]>();
  private readonly heard = new Set<Told>();

  /** `frames`: those of a line that is open already. */
  constructor(
    private readonly contents: WebContents,
    private readonly life: Life,
    frames: Iterable<string> = [],
  ) {
    this.frames = new Set(frames);
    const line = life.to(contents.debugger);
    line.on("message", (_event, method, params, session) => {
      if (method === "Target.attachedToTarget") this.hasFrame(params.sessionId);
      else if (method === "Target.detachedFromTarget") this.frames.delete(params.sessionId);
      for (const heard of this.heard) heard(method, params as never, session || undefined);
    });
    line.on("detach", () => {
      this.frames.clear();
      // A page that is closing loses the line as well, and taken again at once it would never get to its end.
      life.after(0, () => {
        if (this.holders > 0 && !contents.isDestroyed()) this.open();
      });
    });
  }

  private open() {
    const { debugger: line } = this.contents;
    if (line.isAttached()) return;
    line.attach();
    this.findFrames();
    for (const [domain, users] of this.uses) this.tell(`${domain}.enable`, together(users));
  }

  private findFrames(session?: string) {
    this.tell("Target.setAutoAttach", { autoAttach: true, waitForDebuggerOnStart: false, flatten: true, filter: [{ type: "iframe" }] }, session);
  }

  private hasFrame(session: string) {
    this.frames.add(session);
    this.findFrames(session);
  }

  /** Keeps the line open until what it gives back is called. */
  hold(): () => void {
    this.holders++;
    let held = true;
    return () => {
      if (!held) return;
      held = false;
      this.holders--;
      // Another program has the line by then.
      if (this.life.isOver) return;
      if (this.holders === 0 && !this.contents.isDestroyed() && this.contents.debugger.isAttached()) this.contents.debugger.detach();
    };
  }

  /** Has a domain such as `Network` tell of the page, until what it gives back is called by all who asked. */
  turnOn(domain: string, params: Params = {}): () => void {
    const release = this.hold();
    this.open();
    const users = this.uses.get(domain) ?? [];
    const before = users.length === 0 ? undefined : JSON.stringify(together(users));
    users.push(params);
    this.uses.set(domain, users);
    if (JSON.stringify(together(users)) !== before) this.tell(`${domain}.enable`, together(users));
    let on = true;
    return () => {
      if (!on) return;
      on = false;
      users.splice(users.indexOf(params), 1);
      if (users.length === 0) {
        this.uses.delete(domain);
        if (!this.life.isOver) this.tell(`${domain}.disable`);
      }
      release();
    };
  }

  /** The browser tells all it kept of these domains once more, to everybody. `before` is called when nothing comes from them. */
  async tellAgain(domains: string[], before: () => void): Promise<void> {
    await Promise.all(domains.map((domain) => this.send(`${domain}.disable`)));
    before();
    await Promise.all(domains.map((domain) => this.send(`${domain}.enable`, together(this.uses.get(domain) ?? []))));
  }

  /** An error names the method and nothing more: the protocol's own words can quote a cookie. */
  async send<T>(method: string, params: object = {}, session?: string): Promise<T> {
    try {
      this.open();
      return (await this.contents.debugger.sendCommand(method, params, session)) as T;
    } catch {
      throw new Error(`the page did not answer ${method}`);
    }
  }

  /** For what has no answer worth waiting for. */
  tell(method: string, params: object = {}, session?: string) {
    if (!this.contents.isDestroyed()) void this.send(method, params, session).catch(() => {});
  }

  on(heard: Told): () => void {
    this.heard.add(heard);
    return () => void this.heard.delete(heard);
  }
}
