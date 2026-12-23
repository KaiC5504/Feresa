import { dirname, join } from "node:path";
import { app } from "electron";
import type { UpdateReady } from "../src/shell/host";
import { nativeAs } from "./native";
import type { Commands, Shell } from "./shell";

const PREDECESSOR_GOES_WITHIN = 60_000;

interface Native {
  updatesWatch(installDir: string, window: string | null, takingOver: boolean): void;
  updatesOffered(): UpdateReady | null;
  updatesSwap(withCore: boolean, seamless: boolean): Promise<boolean>;
  updatesUndo(): Promise<void>;
  updatesRelaunch(replaced: number | null): Promise<void>;
  updatesSettled(): Promise<void>;
  updatesPredecessorGone(): Promise<void>;
  startedAs(args: string[]): { takesOver: { pid: number; window: number } | null; after: number | null };
  waitForExit(pid: number, atMostMs: number): Promise<boolean>;
  copyPlace(window: number, old: number): void;
  showInPlace(window: number, old: number): boolean;
  signalReady(pid: number): void;
}

const native = nativeAs<Native>();
const started = native.startedAs(process.argv);
const INSTALL_DIR = "--install-dir=";
/** Where Feresa's own programs are. Only the installed `feresa.exe`, which starts this one, says it. */
const installDir = process.argv.find((arg) => arg.startsWith(INSTALL_DIR))?.slice(INSTALL_DIR.length);

const exe = process.platform === "win32" ? ".exe" : "";
export const coreExe = process.env.FERESA_CORE_EXE || join(installDir ?? dirname(process.execPath), `feresa-core${exe}`);

/** An update started this window, and may have swapped the core as well. */
export const afterUpdate = started.takesOver !== null || started.after !== null;

/** Offers staged builds, and takes over from the window a build replaces. */
export class Updates {
  /** Hears whether an update can be put in, for the tray. */
  onOffered: ((ready: UpdateReady | null) => void) | undefined;

  constructor(private readonly shell: Shell) {
    shell.on<UpdateReady | null>("update-offered", (ready) => {
      this.onOffered?.(ready);
      shell.emit("feresa://update", ready);
    });
    // Without a folder of installed programs this window cannot tell what to swap, so it offers no updates.
    if (installDir !== undefined) native.updatesWatch(installDir, dirname(process.execPath), started.takesOver !== null);
  }

  private handle(): number | undefined {
    const { window } = this.shell;
    return window === undefined || window.isDestroyed() ? undefined : Number(window.getNativeWindowHandle().readBigInt64LE());
  }

  /** Before the page is laid out, so it lays out at the size it will show at. */
  prepare() {
    const window = this.handle();
    if (started.takesOver !== null && window !== undefined && !this.shell.noFocus) native.copyPlace(window, started.takesOver.window);
  }

  /** In place of the window's first showing, when it takes over from another. */
  readonly takeOver = started.takesOver === null ? undefined : () => this.show(started.takesOver!);

  private show(from: { pid: number; window: number }) {
    const { window, noFocus } = this.shell;
    const handle = this.handle();
    if (window === undefined || handle === undefined) return;
    if (noFocus) window.showInactive();
    else if (native.showInPlace(handle, from.window)) window.focus();
    native.signalReady(from.pid);
    void native
      .waitForExit(from.pid, PREDECESSOR_GOES_WITHIN)
      .then(() => native.updatesPredecessorGone())
      .catch((error: Error) => console.error(error.message));
  }

  private async relaunch(takeOver: boolean) {
    await native.updatesRelaunch(takeOver ? (this.handle() ?? null) : null);
    this.shell.window?.hide();
    app.quit();
  }

  readonly commands: Commands = {
    update_status: () => native.updatesOffered(),
    update_swap: ({ withCore, seamless }: { withCore: boolean; seamless: boolean }) => native.updatesSwap(withCore, seamless),
    update_undo: () => native.updatesUndo(),
    update_relaunch: ({ takeOver }: { takeOver: boolean }) => this.relaunch(takeOver),
    update_settled: async () => {
      if (installDir !== undefined) await native.updatesSettled();
    },
  };
}
