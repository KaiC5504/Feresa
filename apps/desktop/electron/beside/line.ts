import type { Socket } from "node:net";
import type { Life } from "../life";

/** What one of the two asks, tells, or answers, a line of JSON each. */
type Said = { ask?: number; name: string; args?: unknown } | { answer: number; value?: unknown; refused?: string };

/** Between the window that an update brought and the one from before it, in which the web pages stay. */
export class Line {
  /** Resolves once the other one is gone. */
  readonly closed: Promise<void>;
  private readonly asked = new Map<number, { resolve(value: unknown): void; reject(error: Error): void }>();
  private last = 0;
  private answering = 0;
  private parts: string[] = [];

  constructor(
    readonly socket: Socket,
    life: Life,
    private readonly hears: (name: string, args: never) => unknown,
  ) {
    socket.setEncoding("utf8");
    const heard = life.to(socket);
    heard.on("data", (text: string) => this.read(text));
    heard.on("error", (error: Error) => console.error(`the line to the other window: ${error.message}`));
    this.closed = new Promise((resolve) => {
      const over = () => {
        for (const { reject } of this.asked.values()) reject(new Error("The window with this page has closed."));
        this.asked.clear();
        resolve();
      };
      if (socket.destroyed) over();
      else heard.once("close", over);
    });
  }

  /** Nothing is half said, so another program can go on with the socket. */
  get isSettled() {
    return this.asked.size === 0 && this.answering === 0 && this.parts.length === 0;
  }

  ask<T>(name: string, args?: object): Promise<T> {
    const ask = ++this.last;
    return new Promise<T>((resolve, reject) => {
      if (this.socket.destroyed) return reject(new Error("The window with this page has closed."));
      this.asked.set(ask, { resolve: resolve as (value: unknown) => void, reject });
      this.say({ ask, name, args });
    });
  }

  tell(name: string, args?: object) {
    if (!this.socket.destroyed) this.say({ name, args });
  }

  private say(said: Said) {
    this.socket.write(`${JSON.stringify(said)}\n`);
  }

  private read(text: string) {
    const [first, ...more] = text.split("\n");
    this.parts.push(first!);
    for (const next of more) {
      const whole = this.parts.join("");
      this.parts = [next];
      void this.take(JSON.parse(whole) as Said);
    }
    if (this.parts.length === 1 && this.parts[0] === "") this.parts = [];
  }

  private async take(said: Said) {
    if ("answer" in said) {
      const asked = this.asked.get(said.answer);
      this.asked.delete(said.answer);
      if (said.refused === undefined) asked?.resolve(said.value);
      else asked?.reject(new Error(said.refused));
      return;
    }
    const { ask, name, args } = said;
    this.answering++;
    try {
      const value = await this.hears(name, args as never);
      if (ask !== undefined && !this.socket.destroyed) this.say({ answer: ask, value });
    } catch (error) {
      const refused = error instanceof Error ? error.message : String(error);
      if (ask === undefined) console.error(`${name}: ${refused}`);
      else if (!this.socket.destroyed) this.say({ answer: ask, refused });
    } finally {
      this.answering--;
    }
  }
}
