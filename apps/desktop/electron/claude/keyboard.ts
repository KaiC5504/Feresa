import type { Input, WebContents } from "electron";
import type { KeyEvent } from "./types";

const HELD = { alt: 1, control: 2, meta: 4, shift: 8 } as const;
type Held = keyof typeof HELD;

/**
 * Into the page that `contents` shows and nowhere else: a key sent by the DevTools protocol goes to whatever has the window's
 * focus. Every character is a key as well: `insertText` goes another way, so that a shortcut sent after it can come first,
 * and a `char` alone is lost after a key that somebody held back.
 */
export function press(contents: WebContents, { key, modifiers: held, text }: KeyEvent) {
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
  // Caps Lock makes a capital without Shift, and Electron takes its key for a small letter then.
  if (types) return press(contents, { key, modifiers: shift || key !== key.toLowerCase() ? HELD.shift : 0, text: key });
  const modifiers = (alt ? HELD.alt : 0) | (control ? HELD.control : 0) | (meta ? HELD.meta : 0) | (shift ? HELD.shift : 0);
  press(contents, { key, modifiers, ...(key === "Enter" ? { text: "\r" } : {}) });
}
