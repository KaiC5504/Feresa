import { Marked } from "marked";
import { describe, expect, it } from "vitest";
import { createGrowingLexer } from "./growing";

const md = new Marked({ gfm: true, breaks: true });

const PIECES = [
  "Some words", "more `code` and **bold**", "\n", "\n", "\n\n", "\n\n", " ", "  ", "    ", "\t", "- ", "- item\n", "* star\n", "+ plus\n",
  "1. one\n", "2. two\n", "2) other\n", "- [ ] to do\n", "- [x] done\n", "  - nested\n", "  more of it\n", "- a\n\n", "- ", "-", "--", "---\n", "===\n",
  "# Title\n", "#", "```\n", "```ts\n", "let a = 1;\n", "~~~\n", "> quote\n", "> - in a quote\n", "| a | b |\n", "| --- | --- |\n", "| 1 | 2 |\n",
  "| 3 | `4` |\n", "|", "| :-: |", "<div>\n", "</div>\n", "<b>", "<!-- ", "-->", "[link](https://a.b)", "[ref]", "[ref]: https://c.d\n",
  "[ref]: https://c.d \"tit", "[two\n", "words]: https://g.h\n", "[two words] ", "- > [q]: https://q.r\n", "[q] ", "<a href=\"x\">", "</a>", "\\[", "\"", "***", "_", "\\", "&amp;", "https://e.f ", "é", "🙂", "\r\n",
];

/** A small seeded generator, so that a failure can be run again. */
function random(seed: number) {
  let state = seed;
  return () => {
    state = (state * 1664525 + 1013904223) >>> 0;
    return state / 2 ** 32;
  };
}

function expectSame(text: string, steps: number[], name: string) {
  const lex = createGrowingLexer(md);
  let at = 0;
  for (const step of steps) {
    at = Math.min(text.length, at + step);
    const now = text.slice(0, at);
    const [got, wanted] = [lex(now), md.lexer(now)];
    const same = JSON.stringify([got, got.links]) === JSON.stringify([wanted, wanted.links]);
    expect(same, `${name}: ${JSON.stringify(now)}`).toBe(true);
    if (at === text.length) break;
  }
}

describe("a text read as it grows", () => {
  it("has at every step the blocks that reading all of it gives", () => {
    for (let seed = 1; seed <= 1500; seed++) {
      const next = random(seed);
      // Few kinds in one text, so that lists and tables get long.
      const kinds = Array.from({ length: 2 + Math.floor(next() * 6) }, () => PIECES[Math.floor(next() * PIECES.length)]!);
      const text = Array.from({ length: 4 + Math.floor(next() * 24) }, () => kinds[Math.floor(next() * kinds.length)]!).join("");
      const steps = Array.from({ length: text.length }, () => (seed % 2 === 0 ? 1 : 1 + Math.floor(next() * 7)));
      expectSame(text, steps, `seed ${seed}`);
    }
  }, 120_000);

  it("keeps the blocks, items and rows that are finished", () => {
    const lex = createGrowingLexer(md);
    const list = "Words.\n\n- one\n- two\n- three\n- fo";
    const before = lex(list);
    const after = lex(`${list}ur`);
    expect(after[0]).toBe(before[0]);
    const items = (tokens: typeof before) => (tokens[2] as { items: unknown[] }).items;
    expect(items(after)[0]).toBe(items(before)[0]);
    expect(items(after)).toHaveLength(4);

    const table = "| a | b |\n| --- | --- |\n| 1 | 2 |\n| 3 | 4 |\n| 5 ";
    const rows = (tokens: typeof before) => (tokens[0] as { rows: unknown[] }).rows;
    const first = lex(table);
    const then = lex(`${table}| 6 |`);
    expect(rows(then)[1]).toBe(rows(first)[1]);
    expect(rows(then)).toHaveLength(3);
  });

  it("starts over with a text that is not the last one grown", () => {
    const lex = createGrowingLexer(md);
    lex("- a\n- b\n- c\n- d");
    expect(JSON.stringify(lex("# Other\n\nwords"))).toBe(JSON.stringify(md.lexer("# Other\n\nwords")));
  });
});
