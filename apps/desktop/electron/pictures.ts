import { writeFile } from "node:fs/promises";
import { join } from "node:path";
import { app, clipboard } from "electron";
import type { Commands } from "./shell";

/** Puts it in Downloads under the name and the time, and answers with the file's name. */
export async function savePicture(name: string, png: Uint8Array): Promise<string> {
  const now = new Date();
  const at = [now.getFullYear(), now.getMonth() + 1, now.getDate(), now.getHours(), now.getMinutes(), now.getSeconds()].map((n) => String(n).padStart(2, "0"));
  const file = `${name.replace(/[^\p{L}\p{N} ()._-]/gu, "")} ${at.slice(0, 3).join("-")} ${at.slice(3).join(".")}.png`;
  await writeFile(join(app.getPath("downloads"), file), png, { flag: "wx" });
  return file;
}

/** How password managers mark what is for nobody else. */
const PRIVATE = 'electron application/osclipboard;format="ExcludeClipboardContentFromMonitorProcessing"';

export const pictures: Commands = {
  clipboard_text: async () => ((await clipboard.has(PRIVATE)) ? null : clipboard.readText()),
  picture_save: ({ name, png }: { name: string; png: Uint8Array }) => savePicture(String(name), png),
};
