import type { SimulatorPart, SimulatorStep } from "../../src/simulator/shell";

const KINDS: Record<string, SimulatorPart["kind"]> = { s: "size", c: "config", k: "key", d: "delta" };
/** Ends the words of the script and starts the program's messages. */
const BEGINS = Buffer.from("\0feresa\n");

/**
 * Reads what a simulator's connection says: lines of words first, of which "step: <name>" is how far the start is, then
 * the program's messages.
 */
export class PartReader {
  /** What came and is not whole yet. */
  rest: Buffer;
  private begun: boolean;
  /** What was said that is not a step: why it did not start. */
  words: string;

  /** `from`: where another one stopped reading. */
  constructor(
    private readonly on: { step(step: SimulatorStep): void; begin(): void; part(part: Omit<SimulatorPart, "udid">): void },
    from: { rest: Buffer; begun: boolean; words: string } = { rest: Buffer.alloc(0), begun: false, words: "" },
  ) {
    this.rest = from.rest;
    this.begun = from.begun;
    this.words = from.words;
  }

  push(chunk: Buffer) {
    this.rest = this.rest.length === 0 ? chunk : Buffer.concat([this.rest, chunk]);
    if (!this.begun && !this.readWords()) return;
    let at = 0;
    while (this.rest.length >= at + 4) {
      const end = at + 4 + this.rest.readUInt32BE(at);
      if (this.rest.length < end) break;
      const kind = KINDS[String.fromCharCode(this.rest[at + 4]!)];
      if (kind !== undefined) this.on.part({ kind, data: new Uint8Array(this.rest.subarray(at + 5, end)) });
      at = end;
    }
    this.rest = this.rest.subarray(at);
  }

  private readWords(): boolean {
    const begins = this.rest.indexOf(BEGINS);
    const until = begins >= 0 ? begins : this.rest.lastIndexOf("\n") + 1;
    for (const line of this.rest.subarray(0, until).toString().split("\n")) {
      const step = /^step: (\w+)$/.exec(line)?.[1];
      if (step !== undefined) this.on.step(step as SimulatorStep);
      else if (line.trim() !== "") this.words += `${line}\n`;
    }
    this.rest = this.rest.subarray(begins >= 0 ? begins + BEGINS.length : until);
    if (begins < 0) return false;
    this.begun = true;
    this.on.begin();
    return true;
  }
}
