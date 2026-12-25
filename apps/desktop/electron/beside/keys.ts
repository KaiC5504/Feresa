import type { Input, WebContents } from "electron";

/** One key as it is said to the other window. */
export type Key = Pick<Input, "key" | "shift" | "control" | "alt">;

/** An input method takes the first itself, and the others come with the key that they are for. */
const NOT_ALONE = new Set(["Process", "Shift", "Control", "Alt", "AltGraph", "Meta"]);

export function keyOf({ type, key, isComposing, shift, control, alt }: Input): Key | undefined {
  return type !== "keyDown" || isComposing || NOT_ALONE.has(key) ? undefined : { key, shift, control, alt };
}

/** Whether it writes `key` itself. Control with Alt is how some keyboards write a further letter. */
const writes = ({ key, control, alt }: Key) => [...key].length === 1 && control === alt;

/** Gives `contents` keys that another interface did not take. */
export async function press(contents: Pick<WebContents, "insertText" | "sendInputEvent">, keys: Key[]) {
  for (const typed of keys) {
    const { key, shift, control, alt } = typed;
    if (writes(typed)) {
      await contents.insertText(key);
      continue;
    }
    const modifiers = [...(shift ? ["shift" as const] : []), ...(control ? ["control" as const] : []), ...(alt ? ["alt" as const] : [])];
    const keyCode = key.replace(/^Arrow/, "");
    contents.sendInputEvent({ type: "keyDown", keyCode, modifiers });
    // Only this one starts a line.
    if (key === "Enter" && !control && !alt) contents.sendInputEvent({ type: "char", keyCode: "\r", modifiers });
    contents.sendInputEvent({ type: "keyUp", keyCode, modifiers });
  }
}
