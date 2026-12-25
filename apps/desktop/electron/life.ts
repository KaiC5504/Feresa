import type { EventEmitter } from "node:events";

type Handler = (...args: never[]) => void;
type Listens = "on" | "once" | "prependListener";

/**
 * All that a part of the window's program listens to and waits for, which ends together: an update puts other code in
 * its place, while the pages and the window it listened to go on.
 */
export class Life {
  isOver = false;
  private readonly ends = new Set<() => void>();
  private readonly parts = new Set<Life>();

  /** Called when it is over. What it gives back takes that away. */
  then(end: () => void): () => void {
    this.ends.add(end);
    return () => void this.ends.delete(end);
  }

  /** Listens to `of` until it is over. */
  to<E extends EventEmitter>(of: E): Pick<E, Listens> {
    const listen = (how: Listens) => (event: string, handler: Handler) => {
      if (this.isOver) return;
      const heard: Handler = how !== "once" ? handler : (...args) => (stop(), handler(...args));
      const stop = this.then(() => of.off(event, heard as () => void));
      of[how](event, heard as () => void);
    };
    return { on: listen("on"), once: listen("once"), prependListener: listen("prependListener") } as unknown as Pick<E, Listens>;
  }

  /** What it gives back stops it. */
  every(ms: number, work: () => void): () => void {
    if (this.isOver) return () => {};
    const timer = setInterval(work, ms);
    const forget = this.then(() => clearInterval(timer));
    return () => (forget(), clearInterval(timer));
  }

  after(ms: number, work: () => void): () => void {
    if (this.isOver) return () => {};
    const timer = setTimeout(() => (forget(), work()), ms);
    const forget = this.then(() => clearTimeout(timer));
    return () => (forget(), clearTimeout(timer));
  }

  /** One that can be over before this one, and is with it at the latest. */
  part(): Life {
    const part = new Life();
    if (this.isOver) return part.end(), part;
    this.parts.add(part);
    part.then(() => this.parts.delete(part));
    return part;
  }

  end() {
    if (this.isOver) return;
    this.isOver = true;
    for (const part of [...this.parts]) part.end();
    for (const end of [...this.ends]) end();
    this.ends.clear();
  }

  /** How much there is to end. */
  get size(): number {
    return [...this.parts].reduce((sum, part) => sum + part.size, this.ends.size);
  }
}
