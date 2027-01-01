import type { BrowserWindow } from "electron";
import { expect, test, vi } from "vitest";
import { comeToFront } from "./front";

function windowAt({ isFocused = false } = {}) {
  const done: string[] = [];
  const window = {
    isFocused: () => isFocused,
    setAlwaysOnTop: (on: boolean) => void done.push(on ? "on top" : "as before"),
    focus: vi.fn(() => void done.push("focus")),
  } as unknown as BrowserWindow;
  return { window, done };
}

test("the window comes up over the others, and does not stay on top of them", () => {
  const { window, done } = windowAt();
  comeToFront({ noFocus: false, isSeen: true, window });
  expect(done).toEqual(["on top", "as before", "focus"]);
});

test.each([
  ["in a run that must not take the focus", { noFocus: true, isSeen: true }, {}],
  ["put away by the owner", { noFocus: false, isSeen: false }, {}],
  ["in front already", { noFocus: false, isSeen: true }, { isFocused: true }],
])("a window is left as it is: %s", (_, shell, how) => {
  const { window, done } = windowAt(how);
  comeToFront({ ...shell, window });
  expect(done).toEqual([]);
});
