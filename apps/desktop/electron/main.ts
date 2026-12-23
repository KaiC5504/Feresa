import { mkdirSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { basename, dirname, extname, join, normalize, sep } from "node:path";
import { app, BrowserWindow, ipcMain, protocol, screen, shell } from "electron";
import { outsideLink } from "./address";
import { ensureCore } from "./core";
import { guard, PARTITION, Pages } from "./pages";
import * as picker from "./picker";

const ORIGIN = "feresa://app";
const env = (name: string) => process.env[name] || undefined;
const noFocus = env("FERESA_NO_FOCUS") === "1";
const offScreen = noFocus && env("FERESA_OFF_SCREEN") === "1";
const [WIDTH, HEIGHT] = [1440, 900];
const NAME = "Feresa Trial";
const PAGE = join(__dirname, "page");
const exe = process.platform === "win32" ? ".exe" : "";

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

const dataDir = env("FERESA_DATA_DIR") ?? join(process.env.LOCALAPPDATA ?? app.getPath("appData"), NAME);
const coreExe = env("FERESA_CORE_EXE") ?? join(dirname(process.execPath), `feresa-core${exe}`);
mkdirSync(dataDir, { recursive: true });
app.setName(NAME);
app.setAppUserModelId("dev.feresa.trial");
app.setPath("userData", join(dataDir, "electron"));
// Windows calls a window off the screen covered, and Chromium then stops drawing it.
if (noFocus) app.commandLine.appendSwitch("disable-features", "CalculateNativeWinOcclusion");
protocol.registerSchemesAsPrivileged([
  { scheme: "feresa", privileges: { standard: true, secure: true, supportFetchAPI: true, codeCache: true } },
]);

let window: BrowserWindow | undefined;
const emit = (event: string, payload: unknown) => {
  if (window !== undefined && !window.isDestroyed()) window.webContents.send("event", event, payload);
};
const pages = new Pages(emit, () => window?.webContents);

let checking: ReturnType<typeof ensureCore> | undefined;
/** One check at a time; the page asks again whenever its connection drops. */
function core() {
  checking ??= ensureCore(dataDir, coreExe, true).finally(() => (checking = undefined));
  return checking;
}

function appear() {
  if (window === undefined || window.isVisible()) return;
  if (noFocus) window.showInactive();
  else {
    window.maximize();
    window.focus();
  }
}

const commands: Record<string, (args: never) => unknown> = {
  ...pages.commands,
  core_endpoint: core,
  open_external: ({ url }: { url: string }) => shell.openExternal(outsideLink(url)),
  page_ready: appear,
  notify: () => undefined,
  exit_app: () => app.quit(),
  hides_pointer_while_typing: () => true,
  update_status: () => null,
  update_settled: () => undefined,
  window_minimize: () => window?.minimize(),
  window_toggle_maximize: () => (window?.isMaximized() ? window.unmaximize() : window?.maximize()),
  window_close: () => window?.close(),
  window_is_maximized: () => window?.isMaximized() ?? false,
  picker_open: picker.open,
  picker_list: ({ id, path }: { id: number; path: string }) => picker.list(id, path),
  picker_finish: ({ id, paths }: { id: number; paths: string[] }) => picker.finish(id, paths),
  picker_close: ({ id }: { id: number }) => picker.close(id),
  describe_dropped: ({ path }: { path: string }) => picker.describe(path),
  read_dropped_image: ({ path, maxBytes }: { path: string; maxBytes: number }) => picker.readImage(path, maxBytes),
};

ipcMain.handle("command", async (event, name: string, args: unknown) => {
  try {
    if (event.senderFrame !== window?.webContents.mainFrame || event.senderFrame?.origin !== ORIGIN) throw new Error("Not for this page.");
    if (!Object.hasOwn(commands, name)) throw new Error(`This window has no ${name}.`);
    return { value: await commands[name]!((args ?? {}) as never) };
  } catch (error) {
    return { refused: error instanceof Error ? error.message : String(error) };
  }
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

/** A no-focus run is for tests on a PC in use: bottom right of the main screen, or beyond every one. */
function place(): Electron.BrowserWindowConstructorOptions {
  if (!noFocus) return { center: true };
  if (offScreen) return { x: -20_000, y: 100, focusable: false };
  const { x, y, width, height } = screen.getPrimaryDisplay().workArea;
  return { x: Math.max(x, x + width - WIDTH), y: Math.max(y, y + height - HEIGHT) };
}

function open() {
  window = new BrowserWindow({
    title: NAME,
    width: WIDTH,
    height: HEIGHT,
    minWidth: 960,
    minHeight: 600,
    frame: false,
    show: false,
    backgroundColor: "#131313",
    ...place(),
    webPreferences: { preload: join(__dirname, "preload.cjs"), sandbox: true, contextIsolation: true, webviewTag: true, spellcheck: false },
  });
  window.removeMenu();
  const { webContents } = window;
  window.once("ready-to-show", appear);
  // A page that never paints must not leave the app running unseen.
  setTimeout(appear, 3_000);
  if (noFocus) window.showInactive();
  const told = () => emit("window", window?.isMaximized());
  window.on("maximize", told);
  window.on("unmaximize", told);
  // Links go out through `open_external` only: one from model output can be followed without the chat's click handler.
  webContents.setWindowOpenHandler(() => ({ action: "deny" }));
  webContents.on("will-navigate", (event) => event.preventDefault());
  webContents.on("will-attach-webview", (event, preferences, { partition, src }) => {
    if (partition !== PARTITION || src !== "about:blank") event.preventDefault();
    guard(preferences);
  });
  void window.loadURL(`${ORIGIN}/`);
}

if (app.requestSingleInstanceLock()) {
  app.on("second-instance", () => {
    if (window?.isMinimized()) window.restore();
    if (!noFocus) window?.focus();
  });
  // Starts the core while the window and page load; the page's first ask waits for it.
  core().catch((error: Error) => console.error(error.message));
  app.on("window-all-closed", () => app.quit());
  void app.whenReady().then(() => {
    protocol.handle("feresa", serve);
    open();
  });
} else app.quit();
