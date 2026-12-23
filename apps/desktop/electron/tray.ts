import { Menu, nativeImage, screen, Tray } from "electron";
import { nativeAs } from "./native";
import type { Shell } from "./shell";
import type { Window } from "./window";

interface Icons {
  /** Tells `taskbar` at once, and whenever its light or dark mode may have changed. */
  watchTaskbar(): void;
  trayIcon(mainScale: number): Buffer;
  putWindowIcons(window: Buffer, mainScale: number): boolean;
}

const native = nativeAs<Icons>();

/** Feresa beside the clock. The window's program lives on there when the window is closed. */
export class FeresaTray {
  private tray: Tray | undefined;
  private isUpdateReady = false;

  constructor(
    private readonly shell: Shell,
    private readonly window: Window,
  ) {}

  /** A window that takes over from an older one makes it once that one has gone. */
  build() {
    this.tray = new Tray(this.icon());
    this.tray.setToolTip(this.shell.program.name);
    this.tray.setContextMenu(this.menu());
    this.tray.on("click", () => this.window.reveal());
    this.tray.on("double-click", () => this.window.reveal());
  }

  setUpdateReady(ready: boolean) {
    this.isUpdateReady = ready;
    this.tray?.setContextMenu(this.menu());
  }

  /** Draws the tray's and the window's icons for the taskbar's mode and the screens' scales, also when those change. */
  followTaskbar() {
    const draw = () => this.draw();
    this.shell.on("taskbar", draw);
    screen.on("display-metrics-changed", draw);
    screen.on("display-added", draw);
    screen.on("display-removed", draw);
    // To a screen of another scale, maybe.
    this.shell.window?.on("moved", draw);
    draw();
    native.watchTaskbar();
  }

  private draw() {
    this.tray?.setImage(this.icon());
    const { window } = this.shell;
    if (window === undefined || window.isDestroyed()) return;
    if (!native.putWindowIcons(window.getNativeWindowHandle(), mainScale())) console.error("cannot set the window icon");
  }

  private icon() {
    return nativeImage.createFromBuffer(native.trayIcon(mainScale()));
  }

  private menu() {
    // The page decides: it asks first when agents still work, or when the core must restart.
    const asks = (event: string) => () => {
      this.window.reveal();
      this.shell.emit(event, null);
    };
    return Menu.buildFromTemplate([
      { label: "Open Feresa", click: () => this.window.reveal() },
      ...(this.isUpdateReady ? [{ label: "Update Feresa", click: asks("feresa://update-asked") }] : []),
      { label: "Quit Feresa", click: asks("feresa://quit") },
    ]);
  }
}

/** The taskbar is on the main screen. */
const mainScale = () => screen.getPrimaryDisplay().scaleFactor;
