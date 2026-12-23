import { join } from "node:path";
import { app, BrowserWindow, type BrowserWindowConstructorOptions, screen } from "electron";
import { native } from "./native";
import { guard, PARTITION } from "./pages";
import type { Commands, Shell } from "./shell";

const [WIDTH, HEIGHT] = [1440, 900];
/** A page that never paints must not leave the app running unseen. */
const SHOW_ANYWAY_AFTER = 3_000;

/** Bottom right of the main screen, or beyond every one, for a run that must not come to the front. */
function place({ noFocus, offScreen }: Shell): BrowserWindowConstructorOptions {
  if (!noFocus) return { center: true };
  if (offScreen) return { x: -20_000, y: 100, focusable: false };
  const { x, y, width, height } = screen.getPrimaryDisplay().workArea;
  return { x: Math.max(x, x + width - WIDTH), y: Math.max(y, y + height - HEIGHT) };
}

/** Feresa's window. */
export class Window {
  /** `takeOver` shows it the first time when it takes the place of another. */
  constructor(
    private readonly shell: Shell,
    private readonly takeOver?: () => void,
  ) {}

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
      webPreferences: { preload: join(__dirname, "preload.cjs"), sandbox: true, contextIsolation: true, webviewTag: true, spellcheck: false },
    });
    shell.window = window;
    window.removeMenu();
    window.once("ready-to-show", () => this.appear());
    setTimeout(() => this.appear(), SHOW_ANYWAY_AFTER);
    if (shell.noFocus && this.takeOver === undefined) window.showInactive();
    const told = () => shell.emit("window", window.isMaximized());
    window.on("maximize", told);
    window.on("unmaximize", told);
    const { webContents } = window;
    // Links go out through `open_external` only: one from model output can be followed without the chat's click handler.
    webContents.setWindowOpenHandler(() => ({ action: "deny" }));
    webContents.on("will-navigate", (event) => event.preventDefault());
    webContents.on("will-attach-webview", (event, preferences, { partition, src }) => {
      if (partition !== PARTITION || src !== "about:blank") event.preventDefault();
      guard(preferences);
    });
    void window.loadURL(address);
  }

  /** Shows it for the first time. */
  private appear() {
    const { noFocus, window } = this.shell;
    if (window === undefined || window.isDestroyed() || window.isVisible()) return;
    if (this.takeOver !== undefined) return this.takeOver();
    if (noFocus) return window.showInactive();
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

  readonly commands: Commands = {
    page_ready: () => this.appear(),
    notify: () => undefined,
    exit_app: () => app.quit(),
    hides_pointer_while_typing: () => native.hidesPointerWhileTyping(),
    window_minimize: () => this.shell.window?.minimize(),
    window_toggle_maximize: () => {
      const { window } = this.shell;
      if (window?.isMaximized()) window.unmaximize();
      else window?.maximize();
    },
    window_close: () => this.shell.window?.close(),
    window_is_maximized: () => this.shell.window?.isMaximized() ?? false,
  };
}
