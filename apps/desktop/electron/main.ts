import { copyFileSync, mkdirSync, readFileSync, rmSync, statSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { app, ipcMain, protocol } from "electron";
import { bringPages, folderBeside, folderNow } from "./folders";
import type { Code, Kept, Old, Running, Starter } from "./kept";

// Starts the window's program, and puts the one an update brings in its place while the window goes on. An update that
// changes this file replaces the window.

/** The interface is behind a picture of itself meanwhile. */
const SETTLES_WITHIN = 3_000;
/** A program that fails at once has failed by then. */
const PROVES_ITSELF_WITHIN = 500;
/** As `crates/shell/src/takeover.rs` has it: the web pages stay in the window before this one, which goes on. */
const LEAVES_PAGES = "--leaves-pages-1";
const PARTS = ["code.cjs", "feresa-shell.node"];

type Loaded = Code & { folder: string };

const env = (name: string) => process.env[name] || undefined;

/** Files, by what they are on the disk, not by name. */
const loaded = new Set<string>();
let copies = "";

/** With a native module that no program of this window has used. */
function load(folder: string): Loaded {
  const file = (of: string) => {
    const { dev, ino } = statSync(join(of, PARTS[1]!), { bigint: true });
    return `${dev} ${ino}`;
  };
  let from = folder;
  // Builds share equal files as hard links, and Windows gives out one that is loaded again with all it holds. The
  // program from before would end the next one's.
  if (loaded.has(file(folder))) {
    from = join(copies, `${process.pid}-${loaded.size}`);
    mkdirSync(from, { recursive: true });
    for (const part of PARTS) copyFileSync(join(folder, part), join(from, part));
  }
  loaded.add(file(from));
  const require = createRequire(__filename);
  try {
    return { ...(require(join(from, PARTS[0]!)) as Code), folder: from };
  } catch (error) {
    // Its native module may have come first, with threads of its own.
    (require.cache[join(from, PARTS[1]!)]?.exports as Old["native"] | undefined)?.close();
    throw error;
  } finally {
    // They would stay there after the program's end, with all that it holds.
    for (const part of PARTS) delete require.cache[join(from, part)];
  }
}

function isSame(one: string, other: string) {
  try {
    return PARTS.every((part) => readFileSync(join(one, part)).equals(readFileSync(join(other, part))));
  } catch {
    return false;
  }
}

let code = load(join(__dirname, "code"));
let running: Running;
/** What there is to go back to while the new program has yet to prove itself. */
let before: { code: Loaded; kept: Kept } | undefined;
let swappedAt = 0;

function put(next: Loaded, kept: Kept) {
  const last = code;
  try {
    running.end();
    running = next.start(starter, kept);
    code = next;
  } catch (error) {
    running = last.start(starter, { ...kept, isBack: true });
    throw error;
  }
}

function proven() {
  before = undefined;
  process.off("uncaughtException", failed);
}

function goBack() {
  if (before === undefined) return;
  const { code: last, kept } = before;
  proven();
  let now = kept;
  try {
    now = running.keep();
  } catch (error) {
    console.error("the new program did not hand back what it holds", error);
  }
  code = last;
  try {
    running.end();
    running = last.start(starter, { ...now, isBack: true });
  } catch (error) {
    console.error("what the new program handed back was of no use", error);
    running = last.start(starter, { ...kept, isBack: true });
  }
}

function failed(error: Error) {
  console.error("the new program failed", error);
  goBack();
}

const starter: Starter = {
  folder: __dirname,
  heard: (told) => running.hears(told),
  emit: (event, payload) => running.emit(event, payload),
  async swap(folder) {
    if (isSame(code.folder, folder)) return;
    const next = load(folder);
    for (const until = Date.now() + SETTLES_WITHIN; !running.isSettled(); await sleep(10))
      if (Date.now() > until) throw new Error("Something in the window did not come to its end.");
    const [last, kept] = [code, running.keep()];
    put(next, kept);
    before = { code: last, kept };
    swappedAt = Date.now();
    process.on("uncaughtException", failed);
  },
  goBack,
  async stays() {
    await sleep(Math.max(0, swappedAt + PROVES_ITSELF_WITHIN - Date.now()));
    if (before === undefined) throw new Error("The new Feresa did not stay up.");
    proven();
  },
};

const program = code.program();
mkdirSync(program.data, { recursive: true });
app.setName(program.name);
app.setAppUserModelId(program.appId);
app.setPath("userData", process.argv.includes(LEAVES_PAGES) ? folderBeside(program.data) : folderNow(program.data));
copies = join(app.getPath("userData"), "code");
// Windows calls a window off the screen covered, and Chromium then stops drawing it. One check wants just that.
if (env("FERESA_NO_FOCUS") === "1" && env("FERESA_COVERED") !== "1") app.commandLine.appendSwitch("disable-features", "CalculateNativeWinOcclusion");
// For the checks, also of a window that an update starts; the owner's Feresa opens no port.
if (program.dev && env("FERESA_DEBUG_PORT")) app.commandLine.appendSwitch("remote-debugging-port", env("FERESA_DEBUG_PORT"));
if (program.dev && env("FERESA_SCALE")) app.commandLine.appendSwitch("force-device-scale-factor", env("FERESA_SCALE"));
protocol.registerSchemesAsPrivileged([
  { scheme: "feresa", privileges: { standard: true, secure: true, supportFetchAPI: true, codeCache: true } },
]);

ipcMain.handle("command", (event, name: string, args: unknown) => running.command(event, name, args));
// Only the preload script can send this, so the page cannot name a file that was not dropped.
ipcMain.handle("dropped", (event, paths: string[]) => running.dropped(event, paths));
void app.whenReady().then(() => {
  protocol.handle("feresa", (request) => running.serve(request));
  if (!app.hasSingleInstanceLock()) return;
  try {
    rmSync(copies, { recursive: true, force: true });
  } catch {
    // The window this one takes over from still runs from there.
  }
});

if (!process.argv.includes(LEAVES_PAGES) && app.requestSingleInstanceLock()) bringPages(program.data);
running = code.start(starter);
