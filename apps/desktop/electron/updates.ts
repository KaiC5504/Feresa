import { dirname, join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { app, type BrowserWindow } from "electron";
import type { NextCore, UpdateReady } from "../src/shell/host";
import type { KeptUpdates } from "./kept";
import { nativeAs } from "./native";
import type { Elsewhere } from "./beside/elsewhere";
import type { PagesHost } from "./beside/host";
import type { Commands, Shell } from "./shell";

const PREDECESSOR_GOES_WITHIN = 60_000;
/** A window that nobody sees may draw nothing. */
const DRAWN_WITHIN = 2_000;
const BEYOND_EVERY_SCREEN = [-20_000, 100] as const;

interface Native {
  updatesWatch(installDir: string, window: string | null, takingOver: boolean): void;
  updatesOffered(): UpdateReady | null;
  updatesSwap(withCore: boolean, seamless: boolean, inPlace: boolean): Promise<boolean>;
  updatesStay(): Promise<string>;
  updatesStayed(shows: boolean): Promise<void>;
  coreUpdated(): void;
  updatesNextCore(): Promise<NextCore>;
  updatesUndo(): Promise<void>;
  updatesRelaunch(replaced: number | null, pages: string | null): Promise<void>;
  updatesSettled(): Promise<void>;
  updatesPredecessorGone(): Promise<void>;
  startedAs(args: string[]): { takesOver: { pid: number; window: number } | null; after: number | null; pages: string | null };
  waitForExit(pid: number, atMostMs: number): Promise<boolean>;
  copyPlace(window: number, old: number): void;
  showInPlace(window: number, old: number): void;
  isDrawn(window: number, old: number): boolean;
  signalReady(pid: number): void;
}

const native = nativeAs<Native>();
const started = native.startedAs(process.argv);
/** The pipe to the window from before an update, when the web pages stay in that one. */
export const pagesStayAt = started.takesOver === null ? null : started.pages;
const INSTALL_DIR = "--install-dir=";
/** Where Feresa's own programs are. Only the installed `feresa.exe`, which starts this one, says it. */
export const installDir = process.argv.find((arg) => arg.startsWith(INSTALL_DIR))?.slice(INSTALL_DIR.length);

const exe = process.platform === "win32" ? ".exe" : "";
export const coreExe = process.env.FERESA_CORE_EXE || join(installDir ?? dirname(process.execPath), `feresa-core${exe}`);

/** Offers staged builds, and takes over from the window a build replaces. */
export class Updates {
  /** Where the interface's files are looked for: an update puts its own first, and what still runs of the one before goes on. */
  readonly interfaces: string[];
  /** The interface of an update did not start, and the one from before it is back. */
  wentBack = false;
  /** Hears whether an update can be put in, for the tray. */
  onOffered: ((ready: UpdateReady | null) => void) | undefined;
  /** Where the web pages are until they come over from the window before this one. */
  elsewhere: Elsewhere | undefined;
  /** Keeps the web pages in this window while an update brings the next one. */
  hostPages: (() => PagesHost) | undefined;
  /** This window took the place of another. */
  onTookOver: (() => void) | undefined;
  /** An update started this program, and may have swapped the core as well. */
  readonly isAfterUpdate: boolean;
  /** The interface that loads from here on is one that an update brought. Once another update has begun, it is the one from before. */
  private bringsInterface: boolean;
  private withCore = false;
  /** Until the interface has said how the update inside this window ended. */
  private takingIn: Promise<void> | undefined;
  /** Tells the program from before how its update ended, until it has. */
  private stayed: KeptUpdates["stayed"] | undefined;
  /** The core was reached before this program looked for updates. */
  private hasSettled = false;
  private watches = false;

  /** `isBack`: the program an update brought has failed, and this is the one from before it. */
  constructor(
    private readonly shell: Shell,
    kept?: KeptUpdates,
    private isBack = false,
  ) {
    this.interfaces = kept?.interfaces ?? [join(shell.starter.folder, "page")];
    this.wentBack = isBack || (kept?.wentBack ?? false);
    this.isAfterUpdate = kept?.withCore ?? (started.takesOver !== null || started.after !== null);
    this.bringsInterface = !isBack && (kept !== undefined || started.takesOver !== null || started.after !== null);
    if (isBack) this.interfaces.shift();
    else this.stayed = kept?.stayed;
    shell.on("update-offered", (ready: UpdateReady | null) => this.offered(ready));
    if (!this.isProving) this.watch(kept === undefined && started.takesOver !== null);
  }

  /** The interface has yet to say that this program works. */
  get isProving() {
    return this.stayed !== undefined;
  }

  keep(): KeptUpdates {
    return { interfaces: [...this.interfaces], wentBack: this.wentBack, withCore: this.withCore, stayed: this.stayed ?? ((shows) => native.updatesStayed(shows)) };
  }

  private offered(ready: UpdateReady | null) {
    this.onOffered?.(ready);
    this.shell.emit("feresa://update", ready);
  }

  private watch(takesOver: boolean) {
    // Without a folder of installed programs this window cannot tell what to swap, so it offers no updates.
    if (installDir === undefined) return;
    native.updatesWatch(installDir, dirname(process.execPath), takesOver);
    this.watches = true;
    if (this.hasSettled) void this.settled();
  }

  private async settled() {
    this.hasSettled = true;
    if (this.watches) await native.updatesSettled();
  }

  private handle(): number | undefined {
    const { window } = this.shell;
    return window === undefined || window.isDestroyed() ? undefined : Number(window.getNativeWindowHandle().readBigInt64LE());
  }

  /** Before the page is laid out, so it lays out at the size it will show at. */
  prepare() {
    const { name, appId } = this.shell.program;
    // A pin made from this window would otherwise open this build's own folder, which the next update deletes.
    if (installDir !== undefined) {
      const relaunch = join(installDir, `feresa${exe}`);
      this.shell.window?.setAppDetails({ appId, appIconPath: relaunch, appIconIndex: 0, relaunchCommand: `"${relaunch}"`, relaunchDisplayName: name });
    }
    const { window } = this.shell;
    if (started.takesOver === null || window === undefined || !this.shell.takesPlace) return;
    // Chromium shows a page only in a window that it showed itself once, and `showInPlace` goes past it.
    window.setPosition(...BEYOND_EVERY_SCREEN);
    window.showInactive();
    native.copyPlace(this.handle()!, started.takesOver.window);
    if (window.isVisible()) window.center();
  }

  /** In place of the window's first showing, when it takes over from another. */
  readonly takeOver = started.takesOver === null ? undefined : (window: BrowserWindow) => this.show(window, started.takesOver!);

  private async show(window: BrowserWindow, from: { pid: number; window: number }) {
    if (this.shell.takesPlace) {
      const own = this.handle()!;
      native.showInPlace(own, from.window);
      await Promise.race([this.drawn(window).catch(() => {}), sleep(DRAWN_WITHIN)]);
      if (native.isDrawn(own, from.window) && !this.shell.noFocus && this.elsewhere === undefined) window.focus();
    }
    if (this.elsewhere !== undefined) {
      try {
        await this.elsewhere.takeOver();
      } catch (error) {
        return this.elsewhere.fail(error as Error);
      }
      this.onTookOver?.();
      return native.signalReady(from.pid);
    }
    native.signalReady(from.pid);
    await native.waitForExit(from.pid, PREDECESSOR_GOES_WITHIN);
    await native.updatesPredecessorGone();
  }

  /** Its page has laid out at the window's size, and that has been drawn. */
  private async drawn(window: BrowserWindow) {
    const { webContents } = window;
    const width = window.getContentBounds().width / webContents.getZoomFactor();
    await webContents.executeJavaScript(`new Promise((done) => {
      const look = () => (Math.abs(innerWidth - ${width}) < 2 ? requestAnimationFrame(() => requestAnimationFrame(() => done())) : requestAnimationFrame(look));
      look();
    })`);
    await webContents.capturePage();
  }

  /** The window as it is, for the moment in which its interface changes. */
  private async picture(): Promise<string | null> {
    const { window } = this.shell;
    if (window === undefined || !window.isVisible() || window.isMinimized()) return null;
    const image = await window.webContents.capturePage();
    return image.isEmpty() ? null : image.toDataURL();
  }

  /** Takes back an update inside this window whose interface ended before it could say how that went. False without one. */
  async interfaceGone(): Promise<boolean> {
    if (this.takingIn === undefined && !this.isProving) return false;
    await this.takingIn?.catch(() => {});
    await this.takenIn(false).catch((error: Error) => console.error(`the update was not taken back: ${error.message}`));
    return true;
  }

  private takeIn(withCore: boolean) {
    return (this.takingIn = this.bringIn(withCore));
  }

  private async bringIn(withCore: boolean) {
    const app = join(await native.updatesStay(), "resources", "app");
    this.wentBack = false;
    this.isBack = false;
    this.withCore = withCore;
    this.bringsInterface = true;
    this.interfaces.unshift(join(app, "page"));
    if (withCore) native.coreUpdated();
    await this.shell.starter.swap(join(app, "code"));
  }

  private async takenIn(shows: boolean) {
    const { starter } = this.shell;
    const { stayed } = this;
    this.takingIn = undefined;
    if (!shows) this.bringsInterface = false;
    if (stayed === undefined) {
      if (shows && this.isBack) throw new Error("The new Feresa did not stay up.");
      if (!shows && !this.isBack) {
        this.wentBack = true;
        if (this.interfaces.length > 1) this.interfaces.shift();
        // The next program is there already when the interface ended while that one came.
        if (this.shell.life.isOver) starter.goBack();
      }
      return native.updatesStayed(shows);
    }
    if (shows) await starter.stays();
    else starter.goBack();
    await stayed(shows);
    if (!shows) return;
    this.stayed = undefined;
    this.watch(false);
    this.offered(null);
  }

  private async relaunch(takeOver: boolean, pagesStay: boolean) {
    const host = takeOver && pagesStay ? this.hostPages?.() : undefined;
    try {
      await native.updatesRelaunch(takeOver ? (this.handle() ?? null) : null, (await host?.listen()) ?? null);
    } catch (error) {
      if (host?.isHosting) {
        // Only the pages are left here, so what was there before the update starts anew.
        if (installDir !== undefined) app.relaunch({ execPath: join(installDir, `feresa${exe}`), args: [] });
        return host.settled();
      }
      host?.close();
      throw error;
    }
    if (host?.isHosting) return host.settled();
    host?.close();
    this.shell.isReplaced = true;
    this.shell.window?.hide();
    app.quit();
  }

  readonly commands: Commands = {
    update_status: () => native.updatesOffered(),
    update_swap: ({ withCore, seamless, inPlace }: { withCore: boolean; seamless: boolean; inPlace: boolean }) => {
      this.bringsInterface = false;
      return native.updatesSwap(withCore, seamless, inPlace);
    },
    update_brought: () => this.bringsInterface,
    interface_picture: () => this.picture(),
    interface_hold: () => this.shell.hold(),
    interface_listens: () => this.shell.release(),
    update_take_in: ({ withCore }: { withCore: boolean }) => this.takeIn(withCore),
    update_taken_in: ({ shows }: { shows: boolean }) => this.takenIn(shows),
    update_next_core: () => native.updatesNextCore(),
    update_core_changed: () => {
      native.coreUpdated();
      return native.updatesStayed(true);
    },
    update_undo: () => native.updatesUndo(),
    update_relaunch: ({ takeOver, pagesStay }: { takeOver: boolean; pagesStay: boolean }) => this.relaunch(takeOver, pagesStay),
    update_settled: () => this.settled(),
  };
}
