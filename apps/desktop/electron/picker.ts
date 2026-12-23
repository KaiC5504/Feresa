import { existsSync, statSync } from "node:fs";
import { readdir, readFile, stat } from "node:fs/promises";
import { homedir } from "node:os";
import { basename, dirname, extname, join, resolve } from "node:path";
import { app } from "electron";
import type { DiskEntry, DiskListing, DroppedFile, DroppedImage, OpenedPicker } from "../src/shell/host";

const IMAGES: Record<string, string> = {
  ".png": "image/png",
  ".jpg": "image/jpeg",
  ".jpeg": "image/jpeg",
  ".gif": "image/gif",
  ".webp": "image/webp",
};

let shown = { id: 0, listed: new Set<string>() };
/** What the owner picked, each to be read once. */
const picked = new Set<string>();

export function open(): OpenedPicker {
  shown = { id: shown.id + 1, listed: new Set() };
  const places = [
    { kind: "home", path: homedir() },
    { kind: "desktop", path: app.getPath("desktop") },
    { kind: "documents", path: app.getPath("documents") },
    { kind: "downloads", path: app.getPath("downloads") },
  ] as const;
  const drives = process.platform === "win32" ? [..."CDEFGHIJKLMNOPQRSTUVWXYZ"].map((letter) => `${letter}:\\`) : ["/"];
  return { id: shown.id, places: [...places], drives: drives.filter((drive) => existsSync(drive)) };
}

export async function list(id: number, written: string): Promise<DiskListing> {
  if (id !== shown.id) throw new Error("This picker is closed.");
  const { listed } = shown;
  let path = resolve(written);
  let file: string | undefined;
  if (statSync(path).isFile()) {
    file = path;
    path = dirname(path);
  }
  const entries = await Promise.all(
    (await readdir(path, { withFileTypes: true })).map(async ({ name }): Promise<DiskEntry | undefined> => {
      const at = join(path, name);
      const of = await stat(at).catch(() => undefined);
      if (of === undefined) return undefined;
      const folder = of.isDirectory();
      listed.add(at);
      return { name, path: at, folder, repository: folder && existsSync(join(at, ".git")), modified_ms: of.mtimeMs, size: of.size };
    }),
  );
  listed.add(path);
  return { path, entries: entries.filter((entry) => entry !== undefined), ...(file === undefined ? {} : { file }) };
}

export function finish(id: number, paths: string[]) {
  if (id !== shown.id || paths.some((path) => !shown.listed.has(path))) throw new Error("That was not in the list.");
  for (const path of paths) picked.add(path);
}

export function close(id: number) {
  if (id === shown.id) shown = { id, listed: new Set() };
}

function take(path: string) {
  if (!picked.delete(path)) throw new Error(`${basename(path)} was not picked.`);
}

export async function describe(path: string): Promise<DroppedFile> {
  take(path);
  return { kind: (await stat(path)).isDirectory() ? "folder" : "file" };
}

export async function readImage(path: string, maxBytes: number): Promise<DroppedImage> {
  take(path);
  const media_type = IMAGES[extname(path).toLowerCase()];
  if (media_type === undefined) return { kind: "unsupported" };
  if ((await stat(path)).size > maxBytes) return { kind: "too_large" };
  return { kind: "image", media_type, data_base64: (await readFile(path)).toString("base64") };
}
