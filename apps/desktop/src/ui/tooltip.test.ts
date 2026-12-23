import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { themeTooltips } from "./tooltip";

let stop: () => void;
let row: HTMLElement;

beforeEach(() => {
  vi.useFakeTimers();
  document.body.innerHTML = `<p id="row" title="cargo test --workspace"><span id="inner">cargo test</span></p><p id="plain">x</p>`;
  row = document.getElementById("row")!;
  stop = themeTooltips();
});

afterEach(() => {
  stop();
  vi.useRealTimers();
});

const tip = () => document.querySelector<HTMLElement>(".tooltip")!;
const over = (id: string) =>
  document.getElementById(id)!.dispatchEvent(new PointerEvent("pointerover", { bubbles: true }));
const out = (id: string, to: string) =>
  document
    .getElementById(id)!
    .dispatchEvent(new PointerEvent("pointerout", { bubbles: true, relatedTarget: document.getElementById(to) }));

test("a_title_shows_in_the_themed_box_and_never_in_the_system_one", () => {
  over("inner");
  expect(row.hasAttribute("title")).toBe(false);
  expect(tip().hidden).toBe(true);
  vi.advanceTimersByTime(500);
  expect(tip().hidden).toBe(false);
  expect(tip().textContent).toBe("cargo test --workspace");
});

test("leaving_puts_the_title_back_and_hides_the_box", () => {
  over("inner");
  vi.advanceTimersByTime(500);
  out("inner", "plain");
  expect(tip().hidden).toBe(true);
  expect(row.getAttribute("title")).toBe("cargo test --workspace");
});

test("moving_inside_the_element_keeps_the_box", () => {
  over("inner");
  vi.advanceTimersByTime(500);
  out("inner", "row");
  expect(tip().hidden).toBe(false);
});

test("a_title_set_again_while_hovered_stays_out_of_the_system_box", async () => {
  over("inner");
  vi.advanceTimersByTime(500);
  row.setAttribute("title", "cargo test --workspace");
  await Promise.resolve();
  expect(row.hasAttribute("title")).toBe(false);
  expect(tip().textContent).toBe("cargo test --workspace");
  row.setAttribute("title", "cargo build");
  await Promise.resolve();
  expect(row.hasAttribute("title")).toBe(false);
  expect(tip().textContent).toBe("cargo build");
  out("inner", "plain");
  expect(tip().hidden).toBe(true);
  expect(row.getAttribute("title")).toBe("cargo build");
});

test("a_click_closes_the_box", () => {
  over("inner");
  vi.advanceTimersByTime(500);
  row.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
  expect(tip().hidden).toBe(true);
  expect(row.getAttribute("title")).toBe("cargo test --workspace");
});

test("a_shortcut_shows_after_the_title_as_written_on_windows", () => {
  document.body.insertAdjacentHTML(
    "beforeend",
    `<button id="toggle" title="Hide right panel" aria-keyshortcuts="Control+Shift+B"></button>`,
  );
  over("toggle");
  vi.advanceTimersByTime(500);
  expect(tip().firstChild!.textContent).toBe("Hide right panel");
  expect(tip().querySelector(".tooltip-keys")!.textContent).toBe("Ctrl+Shift+B");
  out("toggle", "plain");
  over("inner");
  expect(tip().querySelector(".tooltip-keys")).toBeNull();
});
