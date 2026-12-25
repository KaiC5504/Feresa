import { copyFileSync, existsSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

// Where Chromium keeps its files, beside the data. Two programs cannot share one folder, so a window that comes while
// the web pages stay in the one before it takes the other one, and the pages' files follow once that has gone.

const FOLDERS = ["electron", "electron-2"] as const;
const POINTER = "electron-now";
const PAGES = join("Partitions", "pages");
/** What the cookies are locked with. */
const KEYS = "Local State";
/** Says that nothing is to come over from the window before Electron (`moved.ts`). */
export const MOVED = "moved";
/** The older program can hold its files for a moment after its end. */
const TRIES = 50;
const TRY_AGAIN_AFTER = 100;

/** `pagesIn`: the folder that has the pages' files, when that is still the other one. */
type Now = { folder: string; pagesIn?: string };

function read(data: string): Now {
  try {
    const { folder, pagesIn } = JSON.parse(readFileSync(join(data, POINTER), "utf8")) as Now;
    const isOne = (name: unknown) => FOLDERS.some((one) => one === name);
    if (isOne(folder)) return { folder, ...(isOne(pagesIn) && pagesIn !== folder ? { pagesIn: pagesIn! } : {}) };
  } catch {
    // None has come beside another yet.
  }
  return { folder: FOLDERS[0] };
}

function write(data: string, now: Now) {
  const file = join(data, POINTER);
  writeFileSync(`${file}.new`, JSON.stringify(now));
  renameSync(`${file}.new`, file);
}

export const folderNow = (data: string) => join(data, read(data).folder);

const other = ({ folder }: Now) => FOLDERS.find((one) => one !== folder)!;

/** An empty one for a window that comes while the one before goes on. */
export function folderBeside(data: string): string {
  const now = read(data);
  const folder = join(data, other(now));
  if (now.pagesIn !== undefined) throw new Error("The pages of the window before that one have not come over yet.");
  if (existsSync(join(folder, PAGES))) {
    // Nothing knows of these, but they may hold sign-ins.
    rmSync(`${folder}.old`, { recursive: true, force: true });
    renameSync(folder, `${folder}.old`);
  }
  rmSync(folder, { recursive: true, force: true });
  mkdirSync(folder, { recursive: true });
  copyFileSync(join(data, now.folder, KEYS), join(folder, KEYS));
  writeFileSync(join(folder, MOVED), "");
  return folder;
}

/** The window that came beside is there: the next start is in its folder. */
export function stayBeside(data: string) {
  const now = read(data);
  write(data, { folder: other(now), pagesIn: now.folder });
}

/** Brings the pages' files over. No page may be open in either folder. */
export function bringPages(data: string) {
  const { folder, pagesIn } = read(data);
  if (pagesIn === undefined) return;
  const [from, to] = [join(data, pagesIn, PAGES), join(data, folder, PAGES)];
  for (let left = TRIES; existsSync(from); left--) {
    try {
      rmSync(to, { recursive: true, force: true });
      mkdirSync(join(data, folder, "Partitions"), { recursive: true });
      renameSync(from, to);
    } catch (error) {
      if (left > 0) Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, TRY_AGAIN_AFTER);
      else {
        // The sign-ins have a copy of their own; what is stored from here on must not give way to these later.
        console.error(`what sites stored did not come over: ${(error as Error).message}`);
        break;
      }
    }
  }
  write(data, { folder });
  try {
    if (!existsSync(from)) rmSync(join(data, pagesIn), { recursive: true, force: true });
  } catch {
    // The next window that needs the folder empties it.
  }
}
