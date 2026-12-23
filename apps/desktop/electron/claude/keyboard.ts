import type { Input, WebContents } from "electron";
import type { KeyEvent } from "./types";

const HELD = { alt: 1, control: 2, meta: 4, shift: 8 } as const;
type Held = keyof typeof HELD;

/** Into the page that `contents` shows and nowhere else: a key sent by the DevTools protocol goes to whatever has the window's focus. */
export function press(contents: WebContents, { key, modifiers: held, text }: KeyEvent) {
  const isLetter = [...key].length === 1;
  // Electron only knows the keys that are on an American keyboard.
  if (isLetter && text !== undefined && !/^[\x20-\x7e]$/.test(key)) return void contents.insertText(text).catch(() => {});
  const keyCode = key === " " ? "Space" : key.replace(/^Arrow/, "");
  const modifiers = (Object.keys(HELD) as Held[]).filter((name) => held & HELD[name]);
  contents.sendInputEvent({ type: "keyDown", keyCode, modifiers });
  if (text !== undefined) contents.sendInputEvent({ type: "char", keyCode, modifiers });
  contents.sendInputEvent({ type: "keyUp", keyCode, modifiers });
}

/** A key the owner pressed, pressed again in `contents`. */
export function pressAgain(contents: WebContents, { key, alt, control, meta, shift }: Input) {
  // Alt Gr is Ctrl and Alt together, and types a character.
  const types = [...key].length === 1 && control === alt && !meta;
  if (types) return void contents.insertText(key).catch(() => {});
  const modifiers = (alt ? HELD.alt : 0) | (control ? HELD.control : 0) | (meta ? HELD.meta : 0) | (shift ? HELD.shift : 0);
  press(contents, { key, modifiers, ...(key === "Enter" ? { text: "\r" } : {}) });
}
