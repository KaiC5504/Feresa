import { Menu, nativeImage, screen, Tray } from "electron";
import type { Kept } from "./kept";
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
  private isUpdateReady: boolean;

  constructor(
    private readonly shell: Shell,
    private readonly window: Window,
    kept?: Kept["tray"],
  ) {
    this.tray = kept?.tray;
    this.isUpdateReady = kept?.isUpdateReady ?? false;
    if (this.tray !== undefined) this.listen(this.tray);
  }

  keep(): Kept["tray"] {
    return { tray: this.tray, isUpdateReady: this.isUpdateReady };
  }

  build() {
    this.tray = new Tray(this.icon());
    this.tray.setToolTip(this.shell.program.name);
    this.listen(this.tray);
  }

  /** Another window has its own from here on. */
  end() {
    this.tray?.destroy();
    this.tray = undefined;
  }

  private listen(tray: Tray) {
    tray.setContextMenu(this.menu());
    const heard = this.shell.life.to(tray);
    heard.on("click", () => this.window.reveal());
    heard.on("double-click", () => this.window.reveal());
  }

  setUpdateReady(ready: boolean) {
    this.isUpdateReady = ready;
    this.tray?.setContextMenu(this.menu());
  }

  /** Draws the tray's and the window's icons for the taskbar's mode and the screens' scales, also when those change. */
  followTaskbar() {
    const draw = () => this.draw();
    this.shell.on("taskbar", draw);
    const { life, window } = this.shell;
    const screens = life.to(screen);
    screens.on("display-metrics-changed", draw);
    screens.on("display-added", draw);
    screens.on("display-removed", draw);
    // To a screen of another scale, maybe.
    if (window !== undefined) life.to(window).on("moved", draw);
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
