import { mkdirSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { basename, dirname, extname, join, normalize, sep } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { app, ipcMain, type IpcMainInvokeEvent, protocol } from "electron";
import { Claude } from "./claude";
import { files } from "./files";
import { native } from "./native";
import { Pages } from "./pages";
import { type Commands, Shell } from "./shell";
import { SignIns } from "./signIns";
import { toasts } from "./toasts";
import { FeresaTray } from "./tray";
import { updates } from "./updates";
import { Window } from "./window";

const ORIGIN = "feresa://app";
const PAGE = join(__dirname, "page");
/** What is still to be saved gets this long when the program ends. */
const ENDS_WITHIN = 5_000;

const POLICY = [
  "default-src 'self'",
  "connect-src 'self' ws://127.0.0.1:*",
  "img-src 'self' data:",
  "font-src 'self' data:",
  "style-src 'self' 'unsafe-inline'",
].join("; ");
const TYPES: Record<string, string> = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".woff2": "font/woff2",
  ".ttf": "font/ttf",
};

const shell = new Shell();
const { program } = shell;
const exe = process.platform === "win32" ? ".exe" : "";
const coreExe = process.env.FERESA_CORE_EXE || join(dirname(process.execPath), `feresa-core${exe}`);
mkdirSync(program.data, { recursive: true });
app.setName(program.name);
app.setAppUserModelId(program.appId);
app.setPath("userData", join(program.data, "electron"));
// Windows calls a window off the screen covered, and Chromium then stops drawing it.
if (shell.noFocus) app.commandLine.appendSwitch("disable-features", "CalculateNativeWinOcclusion");
protocol.registerSchemesAsPrivileged([
  { scheme: "feresa", privileges: { standard: true, secure: true, supportFetchAPI: true, codeCache: true } },
]);

const window = new Window(shell);
const tray = new FeresaTray(shell, window);
const signIns = new SignIns(shell);
const pages = new Pages(shell);
const claude = new Claude(shell, pages);
const core = () => native.coreEndpoint(coreExe, false);

const commands: Commands = {
  core_endpoint: core,
  ...files,
  ...window.commands,
  ...toasts(shell, window),
  ...pages.commands,
  ...claude.commands,
  ...signIns.commands,
  ...signIns.around(pages.commands),
  ...updates,
};

const isInterface = ({ senderFrame }: IpcMainInvokeEvent) =>
  senderFrame !== null && senderFrame === shell.window?.webContents.mainFrame && senderFrame.origin === ORIGIN;

ipcMain.handle("command", async (event, name: string, args: unknown) => {
  try {
    if (!isInterface(event)) throw new Error("Not for this page.");
    if (!Object.hasOwn(commands, name)) throw new Error(`This window has no ${name}.`);
    return { value: await commands[name]!((args ?? {}) as never) };
  } catch (error) {
    return { refused: error instanceof Error ? error.message : String(error) };
  }
});

// Only the preload script can send this, so the page cannot name a file that was not dropped.
ipcMain.handle("dropped", (event, paths: string[]) => {
  if (isInterface(event)) native.dropped(paths);
});

async function serve(request: Request): Promise<Response> {
  const { host, pathname } = new URL(request.url);
  const path = normalize(join(PAGE, pathname === "/" ? "index.html" : decodeURIComponent(pathname)));
  if (host !== "app" || !path.startsWith(PAGE + sep)) return new Response(null, { status: 404 });
  try {
    const type = TYPES[extname(path)] ?? "application/octet-stream";
    return new Response(new Uint8Array(await readFile(path)), {
      headers: { "content-type": type, "content-security-policy": POLICY, "x-content-type-options": "nosniff" },
    });
  } catch {
    return new Response(`${basename(path)} is not there.`, { status: 404 });
  }
}

let ended = false;
app.on("before-quit", (event) => {
  if (ended) return;
  event.preventDefault();
  void Promise.race([shell.finish(), sleep(ENDS_WITHIN)]).then(() => {
    ended = true;
    app.quit();
  });
});

if (app.requestSingleInstanceLock()) {
  app.on("second-instance", () => window.reveal());
  // Starts the core while the window and page load; the page's first ask waits for it.
  core().catch((error: Error) => console.error(error.message));
  app.on("window-all-closed", () => app.quit());
  void app.whenReady().then(() => {
    protocol.handle("feresa", serve);
    window.open(`${ORIGIN}/`);
    tray.build();
    tray.followTaskbar();
  });
} else {
  ended = true;
  app.quit();
}
