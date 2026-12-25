import type { Input } from "electron";
import { expect, it } from "vitest";
import { type Key, keyOf, press } from "./keys";

const input = (key: string, change: Partial<Input> = {}) =>
  ({ type: "keyDown", key, isComposing: false, shift: false, control: false, alt: false, ...change }) as Input;

async function pressed(...keys: Input[]) {
  const done: string[] = [];
  const contents = {
    insertText: async (text: string) => void done.push(`writes ${text}`),
    sendInputEvent: ({ type, keyCode, modifiers }: { type: string; keyCode?: string; modifiers?: string[] }) =>
      void done.push([type, JSON.stringify(keyCode), ...(modifiers ?? [])].join(" ")),
  };
  await press(contents as never, keys.map(keyOf).filter((key): key is Key => key !== undefined));
  return done;
}

it("writes in the new window what was typed in the older one, in its order", async () => {
  expect(await pressed(input("H", { shift: true }), input("é"), input(" "), input("@", { control: true, alt: true }))).toEqual(["writes H", "writes é", "writes  ", "writes @"]);
});

it("presses the keys that write nothing", async () => {
  expect(await pressed(input("ArrowLeft", { control: true }), input("Backspace"))).toEqual([
    'keyDown "Left" control',
    'keyUp "Left" control',
    'keyDown "Backspace"',
    'keyUp "Backspace"',
  ]);
  expect(await pressed(input("Enter", { shift: true }))).toEqual(['keyDown "Enter" shift', 'char "\\r" shift', 'keyUp "Enter" shift']);
  expect(await pressed(input("b", { control: true }))).toEqual(['keyDown "b" control', 'keyUp "b" control']);
});

it("leaves alone what an input method takes, a modifier by itself and a key let go", () => {
  for (const key of [input("Process"), input("n", { isComposing: true }), input("Shift", { shift: true }), input("a", { type: "keyUp" })]) expect(keyOf(key)).toBeUndefined();
});
