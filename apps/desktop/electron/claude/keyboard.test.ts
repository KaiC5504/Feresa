import type { Input, WebContents } from "electron";
import { expect, it } from "vitest";
import { pressAgain } from "./keyboard";

it("keys_go_on_in_the_order_they_were_pressed_each_as_a_whole_key", () => {
  const sent: string[] = [];
  const contents = {
    insertText: async (text: string) => void queueMicrotask(() => sent.push(`late ${text}`)),
    sendInputEvent: ({ type, keyCode, modifiers = [] }: { type: string; keyCode: string; modifiers?: string[] }) => void sent.push([type, ...modifiers, keyCode].join(" ")),
  } as unknown as WebContents;
  const pressed = (key: string, more: Partial<Input> = {}) => {
    sent.length = 0;
    pressAgain(contents, { key, alt: false, control: false, meta: false, shift: false, ...more } as Input);
    return [...sent];
  };

  expect(pressed("k")).toEqual(["keyDown k", "char k", "keyUp k"]);
  expect(pressed("a", { control: true })).toEqual(["keyDown control a", "keyUp control a"]);
  expect(pressed("é")).toEqual(["keyDown é", "char é", "keyUp é"]);
  expect(pressed("@", { control: true, alt: true })).toEqual(["keyDown @", "char @", "keyUp @"]);
  expect(pressed("K")).toEqual(["keyDown shift K", "char shift K", "keyUp shift K"]);
  expect(pressed("Backspace")).toEqual(["keyDown Backspace", "keyUp Backspace"]);
});
