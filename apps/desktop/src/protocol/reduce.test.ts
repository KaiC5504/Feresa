import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { applyEvent } from "./reduce";
import type { ThreadEvent } from "./ThreadEvent";
import type { ThreadState } from "./ThreadState";

interface ReduceCase {
  before: ThreadState;
  seq: number;
  event: ThreadEvent;
  after: ThreadState;
  verdict: ReturnType<typeof applyEvent>;
}

const dir = join(import.meta.dirname, "../../../../crates/protocol/tests/golden/reduce");
const files = readdirSync(dir).filter((name) => name.endsWith(".json")).sort();

describe("applyEvent follows the recorded reducer cases", () => {
  it("finds the recorded cases", () => {
    expect(files.length).toBeGreaterThan(0);
  });

  for (const file of files) {
    const cases: ReduceCase[] = JSON.parse(readFileSync(join(dir, file), "utf8"));
    cases.forEach((recorded, index) => {
      it(`${file.replace(/\.json$/, "")} #${index + 1}`, () => {
        const state = recorded.before;
        expect(applyEvent(state, recorded.seq, recorded.event)).toBe(recorded.verdict);
        expect(state).toStrictEqual(recorded.after);
      });
    });
  }
});
