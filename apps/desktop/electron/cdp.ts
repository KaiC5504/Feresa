import type { WebContents } from "electron";

export type Told = (method: string, params: never, session: string | undefined) => void;

/** A page's line to the DevTools protocol. Chromium gives us one a page, so whoever needs it shares it. */
export class Cdp {
  private holders = 0;
  private readonly heard = new Set<Told>();

  constructor(private readonly contents: WebContents) {
    const { debugger: line } = contents;
    line.on("message", (_event, method, params, session) => {
      for (const heard of this.heard) heard(method, params as never, session || undefined);
    });
  }

  /** Keeps the line open until what it gives back is called. What a holder turns on ends with the last of them. */
  hold(): () => void {
    this.holders++;
    let held = true;
    return () => {
      if (!held) return;
      held = false;
      this.holders--;
      if (this.holders === 0 && !this.contents.isDestroyed() && this.contents.debugger.isAttached()) this.contents.debugger.detach();
    };
  }

  async send<T>(method: string, params: object = {}, session?: string): Promise<T> {
    const { debugger: line } = this.contents;
    if (!line.isAttached()) line.attach();
    return (await line.sendCommand(method, params, session)) as T;
  }

  on(heard: Told): () => void {
    this.heard.add(heard);
    return () => void this.heard.delete(heard);
  }
}
