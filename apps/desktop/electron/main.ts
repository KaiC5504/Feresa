import { mkdirSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { basename, extname, join, normalize, sep } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { app, ipcMain, type IpcMainInvokeEvent, protocol, session } from "electron";
import { Claude } from "./claude";
import { files } from "./files";
import { FromChrome } from "./fromChrome";
import { moveIn } from "./moved";
import { native } from "./native";
import { PARTITION, Pages } from "./pages";
import { pictures } from "./pictures";
import { type Commands, Shell } from "./shell";
import { SignIns } from "./signIns";
import { Simulators } from "./simulator/simulators";
import { toasts } from "./toasts";
import { Tools } from "./tools";
import { FeresaTray } from "./tray";
import { afterUpdate, coreExe, Updates } from "./updates";
import { Window } from "./window";

const ORIGIN = "feresa://app";
const EMPTY = "/empty";
/** What is still to be saved gets this long when the program ends. */
const ENDS_WITHIN = 5_000;
/** Chromium now and then takes seconds to end, and in an update the screen stands still meanwhile. */
const GONE_WITHIN = 1_000;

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
mkdirSync(program.data, { recursive: true });
app.setName(program.name);
app.setAppUserModelId(program.appId);
app.setPath("userData", join(program.data, "electron"));
// Windows calls a window off the screen covered, and Chromium then stops drawing it. One check wants just that.
if (shell.noFocus && process.env.FERESA_COVERED !== "1") app.commandLine.appendSwitch("disable-features", "CalculateNativeWinOcclusion");
// For the checks, also of a window that an update starts; the owner's Feresa opens no port.
if (program.dev && process.env.FERESA_DEBUG_PORT) app.commandLine.appendSwitch("remote-debugging-port", process.env.FERESA_DEBUG_PORT);
if (program.dev && process.env.FERESA_SCALE) app.commandLine.appendSwitch("force-device-scale-factor", process.env.FERESA_SCALE);
protocol.registerSchemesAsPrivileged([
  { scheme: "feresa", privileges: { standard: true, secure: true, supportFetchAPI: true, codeCache: true } },
]);

const updates = new Updates(shell);
const window = new Window(shell, updates.takeOver);
const tray = new FeresaTray(shell, window);
const signIns = new SignIns(shell);
const fromChrome = new FromChrome(shell, signIns);
updates.onOffered = (ready) => tray.setUpdateReady(ready !== null);
const pages = new Pages(shell);
const tools = new Tools(shell, pages);
const claude = new Claude(shell, pages, tools);
const simulators = new Simulators(shell);
const core = () => native.coreEndpoint(coreExe, afterUpdate);

const commands: Commands = {
  core_endpoint: async () => {
    // One asked for by an interface on its way out would start the core before the update is done with it.
    await shell.listens();
    const endpoint = await core();
    return updates.wentBack ? { ...endpoint, rolled_back: true } : endpoint;
  },
  ...files,
  ...window.commands,
  ...toasts(shell, window),
  ...pages.commands,
  ...tools.commands,
  ...claude.commands,
  ...signIns.commands,
  ...fromChrome.commands,
  ...signIns.around(pages.commands),
  ...simulators.commands,
  ...pictures,
  ...updates.commands,
  // The checks cannot click the tray.
  ...(program.dev ? { dev_tell: ({ event }: { event: string }) => shell.emit(event, null) } : {}),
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
  if (host === "app" && pathname === EMPTY) return new Response("<!doctype html>", { headers: { "content-type": TYPES[".html"]! } });
  const name = pathname === "/" ? "index.html" : decodeURIComponent(pathname);
  for (const folder of updates.interfaces) {
    const path = normalize(join(folder, name));
    if (host !== "app" || !path.startsWith(folder + sep)) return new Response(null, { status: 404 });
    const file = await readFile(path).catch(() => undefined);
    if (file === undefined) continue;
    return new Response(new Uint8Array(file), {
      headers: {
        "content-type": TYPES[extname(path)] ?? "application/octet-stream",
        "content-security-policy": POLICY,
        "x-content-type-options": "nosniff",
      },
    });
  }
  return new Response(`${basename(name)} is not there.`, { status: 404 });
}

// Chromium writes these a few seconds late, and may not get those.
shell.beforeExit(() => [session.defaultSession, session.fromPartition(PARTITION)].forEach((one) => one.flushStorageData()));
app.on("will-quit", () => native.endWithin(GONE_WITHIN));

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
  app.on("window-all-closed", () => {
    // `moveIn` closes windows of its own before Feresa's is there.
    if (shell.window !== undefined) app.quit();
  });
  void app.whenReady().then(async () => {
    protocol.handle("feresa", serve);
    // An update that failed leaves the core from before it, which only knows the window it had then.
    session.defaultSession.webRequest.onBeforeSendHeaders({ urls: ["ws://127.0.0.1/*"] }, ({ requestHeaders }, answer) =>
      answer({ requestHeaders: { ...requestHeaders, Origin: "http://tauri.localhost" } }),
    );
    // Without it the window opens as new, which is better than not at all.
    await moveIn(shell, `${ORIGIN}${EMPTY}`, signIns.folder, signIns.hasProfile).catch((error: Error) => console.error(error.message));
    window.open(`${ORIGIN}/`);
    updates.prepare();
    tray.build();
    tray.followTaskbar();
  });
} else {
  ended = true;
  app.quit();
}
