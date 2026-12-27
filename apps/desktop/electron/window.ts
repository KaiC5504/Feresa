import { join } from "node:path";
import { app, BrowserWindow, type BrowserWindowConstructorOptions, screen } from "electron";
import { editMenu } from "./editMenu";
import { native } from "./native";
import { guard, PARTITION } from "./pages";
import { type Commands, ORIGIN, type Shell } from "./shell";
import { STOPPED } from "./stopped";

const [WIDTH, HEIGHT] = [1440, 900];
/** A page that never paints must not leave the app running unseen. */
const SHOW_ANYWAY_AFTER = 3_000;
/** The window being replaced stays on screen meanwhile, so one taking over can wait longer. */
const TAKE_OVER_ANYWAY_AFTER = 8_000;
/** An interface that ends again sooner would only go on doing so. */
const ENDS_AGAIN_WITHIN = 60_000;
const STOPPED_AGAIN_AFTER = 3_000;
/** All the interface may do beyond an ordinary page: the terminal pastes with it. */
const PERMISSIONS = new Set(["clipboard-read", "clipboard-sanitized-write"]);

/** Shows a window in place of the older one it replaces. */
export type TakeOver = (window: BrowserWindow) => Promise<void>;

/** Bottom right of the main screen, or beyond every one, for a run that must not come to the front. */
function place({ noFocus, offScreen }: Shell): BrowserWindowConstructorOptions {
  if (!noFocus) return { center: true };
  if (offScreen) return { x: -20_000, y: 100, focusable: false };
  const { x, y, width, height } = screen.getPrimaryDisplay().workArea;
  return { x: Math.max(x, x + width - WIDTH), y: Math.max(y, y + height - HEIGHT) };
}

/**
 * Closed to the tray it must still tell what an agent asks, and Claude goes on in its pages: Chromium would slow the
 * timers of a page nobody sees to one a minute, and stop drawing it.
 */
const ALWAYS_AWAKE = { backgroundThrottling: false };

/** Feresa's window. */
export class Window {
  /** In place of hiding, when the owner closes it. */
  onClose: (() => void) | undefined;
  /** The process that draws the interface has ended by itself. */
  onInterfaceGone: (() => void) | undefined;
  private goneAt = Number.NEGATIVE_INFINITY;
  private hasStopped = false;
  private hasAppeared = false;
  private isEnding = false;

  /** With `takeOver`, the window waits for its page to show its content, and that shows it the first time. */
  constructor(
    private readonly shell: Shell,
    private readonly takeOver?: TakeOver,
  ) {
    shell.life.to(app).on("before-quit", () => {
      this.isEnding = true;
    });
  }

  /** The window is there, of the program from before this one. */
  goOn() {
    this.hasAppeared = true;
    if (this.shell.window !== undefined) this.listen(this.shell.window);
  }

  open(address: string) {
    const { shell } = this;
    const window = new BrowserWindow({
      title: shell.program.name,
      width: WIDTH,
      height: HEIGHT,
      minWidth: 960,
      minHeight: 600,
      frame: false,
      show: false,
      backgroundColor: "#131313",
      ...place(shell),
      webPreferences: {
        preload: join(shell.starter.folder, "preload.cjs"),
        sandbox: true,
        contextIsolation: true,
        webviewTag: true,
        spellcheck: false,
        disableHtmlFullscreenWindowResize: true,
        ...ALWAYS_AWAKE,
      },
    });
    shell.window = window;
    window.removeMenu();
    if (this.takeOver === undefined) window.once("ready-to-show", () => this.appear());
    setTimeout(() => this.appear(), this.takeOver === undefined ? SHOW_ANYWAY_AFTER : TAKE_OVER_ANYWAY_AFTER);
    if (shell.noFocus && !(this.takeOver !== undefined && shell.takesPlace)) window.showInactive();
    this.listen(window);
    void window.loadURL(address);
  }

  private listen(window: BrowserWindow) {
    const { shell } = this;
    const heard = shell.life.to(window);
    const told = () => shell.emit("window", window.isMaximized());
    heard.on("maximize", told);
    heard.on("unmaximize", told);
    // The page always takes itself for visible, as it is kept awake.
    const seen = () => shell.emit("seen", this.isSeen());
    heard.on("show", seen);
    heard.on("hide", seen);
    heard.on("minimize", seen);
    heard.on("restore", seen);
    heard.on("page-title-updated", (event) => event.preventDefault());
    // The program lives on in the tray so it can show notifications; Quit is in the tray's menu.
    heard.on("close", (event) => {
      if (this.isEnding) return;
      event.preventDefault();
      if (this.onClose === undefined) window.hide();
      else this.onClose();
    });
    const { webContents } = window;
    webContents.session.setPermissionRequestHandler((_contents, permission, answer) => answer(PERMISSIONS.has(permission)));
    webContents.session.setPermissionCheckHandler((_contents, permission) => PERMISSIONS.has(permission));
    editMenu(webContents, shell.life);
    const page = shell.life.to(webContents);
    // Links go out through `open_external` only: one from model output can be followed without the chat's click handler.
    webContents.setWindowOpenHandler(() => ({ action: "deny" }));
    page.on("will-navigate", (event) => {
      if (this.hasStopped && event.url === `${ORIGIN}/`) this.hasStopped = false;
      else event.preventDefault();
    });
    // The interface from before an update may have asked for quiet, and can end before it takes that back.
    page.on("did-navigate", () => shell.release());
    page.on("render-process-gone", (_event, { reason }) => {
      if (this.isEnding) return;
      console.error(`the interface's process ended: ${reason}`);
      if (this.hasStopped) shell.life.after(STOPPED_AGAIN_AFTER, () => this.load(STOPPED));
      else this.onInterfaceGone?.();
    });
    page.on("will-attach-webview", (event, preferences, params) => {
      if (params.partition !== PARTITION || !/^about:blank(#empty)?$/.test(params.src ?? "")) event.preventDefault();
      // Chromium takes a history only for a page that has loaded nothing at all yet.
      if (params.src !== "about:blank") params.src = "";
      guard(preferences);
    });
  }

  /** After the interface's process has ended. `isAnother`: the one that comes now is not the one that ended. */
  comeBack(isAnother: boolean) {
    const { window } = this.shell;
    if (this.isEnding || window === undefined || window.isDestroyed()) return;
    const isAgain = !isAnother && Date.now() - this.goneAt < ENDS_AGAIN_WITHIN;
    this.goneAt = Date.now();
    // The older window is still there, and goes on when this one gives up.
    if (isAgain && this.takeOver !== undefined && !this.hasAppeared) return app.exit(1);
    this.hasStopped = isAgain;
    this.load(isAgain ? STOPPED : "/");
  }

  private load(path: string) {
    const { window } = this.shell;
    if (window === undefined || window.isDestroyed()) return;
    window.webContents.loadURL(`${ORIGIN}${path}`).catch((error: Error) => console.error(`the window did not load ${path}: ${error.message}`));
  }

  /** Only the first call counts, so a window closed to the tray meanwhile is not shown again. */
  private appear() {
    const { window } = this.shell;
    if (this.hasAppeared || window === undefined || window.isDestroyed()) return;
    this.hasAppeared = true;
    if (this.takeOver === undefined) return this.show(window);
    this.takeOver(window).catch((error: Error) => {
      console.error(`cannot take over from the older window: ${error.message}`);
      this.show(window);
    });
  }

  private show(window: BrowserWindow) {
    // A window of a no-focus run is up from the start.
    if (this.shell.noFocus || window.isVisible()) return;
    window.maximize();
    window.focus();
  }

  /** Brings it back from hidden, minimised or behind others. */
  reveal() {
    const { noFocus, window } = this.shell;
    if (window === undefined || window.isDestroyed()) return;
    if (window.isMinimized()) window.restore();
    if (noFocus) window.showInactive();
    else {
      window.show();
      window.focus();
    }
  }

  private isSeen(): boolean {
    const { window } = this.shell;
    return window !== undefined && !window.isDestroyed() && window.isVisible() && !window.isMinimized();
  }

  readonly commands: Commands = {
    page_ready: () => this.appear(),
    exit_app: () => app.quit(),
    hides_pointer_while_typing: () => native.hidesPointerWhileTyping(),
    window_minimize: () => this.shell.window?.minimize(),
    window_toggle_maximize: () => {
      const { window } = this.shell;
      if (window?.isMaximized()) window.unmaximize();
      else window?.maximize();
    },
    window_close: () => this.shell.window?.close(),
    window_is_seen: () => this.isSeen(),
    window_is_maximized: () => this.shell.window?.isMaximized() ?? false,
  };
}
