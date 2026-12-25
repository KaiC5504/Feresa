import { cleanup, render } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, describe, expect, it } from "vitest";
import { Markdown } from "./Markdown";

afterEach(cleanup);

const PIECES = [
  "Some words ", "`code` and **bold**", "\n", "\n\n", "- item\n", "- ", "- a\n\n", "  - nested\n", "1. one\n", "2. two\n", "- [x] done\n", "# Title\n",
  "```\n", "let a = 1;\n", "- ```\n  b\n  ```\n", "> quote\n", "| a | b |\n| --- | :-: |\n", "| 1 | 2 |\n", "| 3 | `4` |\n", "| <b>5 | 6 |\n", "<b>open ", "- <i>item\n",
  "[link](https://a.b) ", "[x](src/main.ts) ", "[foo\n", "bar]: https://a.b\n", "[foo bar] ", "[foo bar]\n\n", "<a href=\"x\">", "https://e.f ",
];

function random(seed: number) {
  let state = seed;
  return () => {
    state = (state * 1664525 + 1013904223) >>> 0;
    return state / 2 ** 32;
  };
}

describe("a message drawn as it grows", () => {
  it("looks at every step as if it had come at once", () => {
    for (let seed = 1; seed <= 150; seed++) {
      const next = random(seed);
      const kinds = Array.from({ length: 2 + Math.floor(next() * 4) }, () => PIECES[Math.floor(next() * PIECES.length)]!);
      const pieces = Array.from({ length: 4 + Math.floor(next() * 16) }, () => kinds[Math.floor(next() * kinds.length)]!);
      const [text, setText] = createSignal("");
      const grown = render(() => <Markdown text={text()} />);
      for (const piece of pieces) {
        for (const part of [piece.slice(0, 2), piece.slice(2)]) setText((now) => now + part);
        const whole = render(() => <Markdown text={text()} />);
        expect(grown.container.innerHTML, `seed ${seed}: ${JSON.stringify(text())}`).toBe(whole.container.innerHTML);
        whole.unmount();
      }
      grown.unmount();
    }
  }, 120_000);

  it("leaves the finished items, rows and code where they are", () => {
    const [text, setText] = createSignal("- one\n- two\n- three\n- fo");
    const view = render(() => <Markdown text={text()} />);
    const first = view.container.querySelector("li");
    setText("- one\n- two\n- three\n- four\n- five");
    expect(view.container.querySelector("li")).toBe(first);
    expect([...view.container.querySelectorAll("li")].map((li) => li.textContent)).toEqual(["one", "two", "three", "four", "five"]);

    setText("```\na\n");
    const code = view.container.querySelector("code")!.firstChild;
    setText("```\na\nb\nc");
    expect(view.container.querySelector("code")!.firstChild).toBe(code);
    expect(code!.textContent).toBe("a\nb\nc");
  });

  it("links a name once its address has come", () => {
    const [text, setText] = createSignal("See [ref]\n\n- [ref]\n\nMore.\n\n");
    const view = render(() => <Markdown text={text()} />);
    expect(view.container.querySelectorAll("a")).toHaveLength(0);
    setText((now) => `${now}[ref]: https://c.d`);
    expect([...view.container.querySelectorAll("a")].map((a) => a.getAttribute("href"))).toEqual(["https://c.d", "https://c.d"]);
  });

  it("shows the same list twice", () => {
    const list = "- one\n- two\n";
    const view = render(() => <Markdown text={`${list}\nand\n\n${list}`} />);
    expect(view.container.querySelectorAll("li")).toHaveLength(4);
  });
});
