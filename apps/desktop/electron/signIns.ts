import { existsSync } from "node:fs";
import { writeFile } from "node:fs/promises";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { app, session, webContents, WebContentsView, type WebPreferences } from "electron";
import { Cdp } from "./cdp";
import type { KeptSignIns } from "./kept";
import { nativeAs } from "./native";
import { guard, PARTITION } from "./pages";
import type { Commands, Shell } from "./shell";

/** The files, as `crates/shell-node/src/signins.rs` keeps them. The cookies in them are never shown or logged. */
interface Files {
  signInsFind(hasProfile: boolean): Promise<{ browserHasSome: boolean; unreadable: boolean }>;
  signInsMissing(own: object | null): object[];
  signInsAreBack(): boolean;
  signInsAreRestoring(): boolean;
  signInsSave(answer: object | null, clearing: boolean): Promise<boolean>;
  signInsDelete(): Promise<boolean>;
  cookieHost(site: string): string | null;
  cookiesSentTo(answer: object, host: string): { named: object[]; nameless: boolean };
}

const files = nativeAs<Files>();

const PUT_BACK = "Your sign-ins were put back from their backup.";
const SIGN_IN_AGAIN = "Some sites may ask you to sign in again.";
const ONE_IS_LEFT = "Cleared. One embedded page keeps a cookie of this site until the browser closes.";
const NOT_CLEARED = "Not every cookie could be cleared.";

const RESTORES_WITHIN = 10_000;
const SETTLES_WITHIN = 1_500;
/** Keeps a new sign-in within 5 seconds. */
const SAVE_EVERY = 4_000;
/** The hidden page the cookies are asked through outlives the last page tab by this. */
const KEEP_IDLE = 60_000;

/**
 * The cookies that keep the owner signed in on the pages. Chromium forgets those without an end date when it closes.
 *
 * They are read and set through the DevTools protocol: Electron's own `session.cookies` knows no partition, so a cookie
 * of a site inside another would come back as one of the site itself, and the files hold what the protocol gives.
 */
export class SignIns {
  /** The web pages' folder, as Chromium names it. */
  readonly folder = join(app.getPath("userData"), "Partitions", PARTITION.replace("persist:", ""));
  /** In that folder once the sign-ins are: Chromium makes the folder itself before any page is open. */
  private readonly mark = join(this.folder, "has-sign-ins");
  /** Without it the second copy goes in. */
  readonly hasProfile: boolean;
  private back: Promise<void> | undefined;
  private isBack = false;
  private keeper: { view: WebContentsView; cdp: Cdp; ready: Promise<void> } | undefined;
  private line: Promise<unknown> = Promise.resolve();
  private inLineNow = 0;
  private ticking = false;
  private usedAt = 0;
  private saidSignInAgain = false;

  constructor(
    private readonly shell: Shell,
    kept?: KeptSignIns,
  ) {
    shell.beforeExit(() => this.save());
    this.hasProfile = kept?.hasProfile ?? existsSync(this.mark);
    if (kept === undefined) return;
    this.saidSignInAgain = kept.saidSignInAgain;
    if (kept.keeper !== undefined && !kept.keeper.webContents.isDestroyed()) this.keepIn(kept.keeper, Promise.resolve());
    if (!kept.isBack) return;
    this.usedAt = kept.usedAt;
    this.back = this.goOn().catch((error: unknown) => {
      this.back = undefined;
      throw error;
    });
    this.back.then(
      () => this.tick(),
      (error: Error) => console.error(error.message),
    );
  }

  get isSettled() {
    return this.inLineNow === 0 && (this.back === undefined || this.isBack);
  }

  keep(): KeptSignIns {
    const { hasProfile, isBack, keeper, usedAt, saidSignInAgain } = this;
    return { hasProfile, isBack, keeper: keeper?.view, usedAt, saidSignInAgain };
  }

  /** The browser has them all, and the files are as the program before left them: only this module does not know yet. */
  private async goOn() {
    await files.signInsFind(true);
    files.signInsMissing(null);
    files.signInsAreBack();
    this.isBack = true;
  }

  /** Resolves once every sign-in is in the browser again: no page may load before that. */
  async areBack(): Promise<void> {
    this.back ??= this.putBack().catch((error: unknown) => {
      this.back = undefined;
      throw error;
    });
    await this.back;
    this.usedAt = Date.now();
    this.open();
    void this.tick();
  }

  /** False when not everything is on the disk. Without the hidden page no page was open since the last save. */
  async save(): Promise<boolean> {
    if (!this.isBack || this.keeper === undefined) return true;
    // Chromium itself writes the cookies with an end date only every half minute, too late for a PC that shuts down.
    void session.fromPartition(PARTITION).cookies.flushStore().catch(() => {});
    return this.inLine(() => this.write(false));
  }

  /** The page commands that wait for the sign-ins, or save them. */
  around({ browser_attach, browser_settle }: Commands): Commands {
    return {
      browser_attach: async (args: never) => {
        await this.areBack();
        return browser_attach?.(args);
      },
      browser_settle: async (args: never) => {
        const [settled] = await Promise.all([browser_settle?.(args), Promise.race([this.save(), sleep(SETTLES_WITHIN)])]);
        return settled;
      },
    };
  }

  readonly commands: Commands = {
    browser_clear_cookies: async ({ site }: { site: string | null }) => {
      const host = site === null ? undefined : files.cookieHost(site);
      if (host === null) return;
      if (!(await this.clear(host).catch(() => false))) throw new Error(NOT_CLEARED);
    },
  };

  /** Sets each, over one that is there, and gives what the browser then has. One it refuses stops no other. */
  async putIn(cookies: () => object[]): Promise<object> {
    await this.areBack();
    return this.inLine(async () => {
      await Promise.all(cookies().map((cookie) => this.ask("Network.setCookie", cookie).catch(() => {})));
      const answer = await this.all();
      await files.signInsSave(answer, false);
      return answer;
    });
  }

  /** A page another one opened counts too, and that is no `webview`. */
  private get isInUse() {
    const pages = session.fromPartition(PARTITION);
    const keeper = this.keeper?.view.webContents;
    return webContents.getAllWebContents().some((one) => one !== keeper && !one.isDestroyed() && one.session === pages);
  }

  private notice(text: string) {
    this.shell.emit("feresa://browser/notice", text);
  }

  private async putBack() {
    const found = await files.signInsFind(this.hasProfile);
    if (found.unreadable && !this.saidSignInAgain) {
      this.saidSignInAgain = true;
      this.notice(SIGN_IN_AGAIN);
    }
    const put = async () => {
      const own = found.browserHasSome ? await this.all() : null;
      const missing = files.signInsMissing(own);
      await Promise.all(
        missing.map(async (cookie) => {
          const { success } = await this.ask<{ success: boolean }>("Network.setCookie", cookie).catch(() => ({ success: false }));
          if (!success) console.error("a sign-in could not be put back");
        }),
      );
      return true;
    };
    if (!(await Promise.race([put(), sleep(RESTORES_WITHIN, false)]))) throw new Error("The browser did not answer.");
    if (files.signInsAreBack()) this.notice(PUT_BACK);
    await writeFile(this.mark, "");
    this.isBack = true;
  }

  /** One after another, so that an older list is never written over a newer one. */
  private inLine<T>(work: () => Promise<T>): Promise<T> {
    const done = this.line.then(work);
    this.inLineNow++;
    this.line = done.then(
      () => void this.inLineNow--,
      () => void this.inLineNow--,
    );
    return done;
  }

  private async write(clearing: boolean): Promise<boolean> {
    const answer = await this.all().catch(() => null);
    return files.signInsSave(answer, clearing);
  }

  private async tick() {
    if (this.ticking) return;
    this.ticking = true;
    while (this.ticking) {
      await sleep(SAVE_EVERY, undefined, { ref: false });
      if (this.shell.life.isOver) return;
      if (this.isInUse) {
        this.usedAt = Date.now();
        this.open();
      }
      const isRestoring = files.signInsAreRestoring();
      const isSaved = await this.save().catch(() => false);
      if (isSaved && !isRestoring && Date.now() - this.usedAt >= KEEP_IDLE) {
        this.ticking = false;
        void this.inLine(async () => this.dismiss());
      }
    }
  }

  private async clear(host: string | undefined): Promise<boolean> {
    if (host === undefined && !this.hasProfile && this.back === undefined) return files.signInsDelete();
    await this.areBack();
    return this.inLine(async () => {
      if (host === undefined) {
        const isCleared = await this.ask("Network.clearBrowserCookies").then(
          () => true,
          () => false,
        );
        return (await files.signInsDelete()) && isCleared;
      }
      const sent = async () => files.cookiesSentTo(await this.all(), host);
      const { named } = await sent();
      await Promise.all(named.map((cookie) => this.ask("Network.deleteCookies", cookie).catch(() => {})));
      const left = await sent().catch(() => undefined);
      const isSaved = await this.write(true);
      if (!isSaved || left === undefined || left.named.length > 0) return false;
      if (left.nameless) this.notice(ONE_IS_LEFT);
      return true;
    });
  }

  private all(): Promise<object> {
    return this.ask("Network.getAllCookies");
  }

  /** An error names the method and nothing more: the protocol's own words can quote a cookie. */
  private async ask<T>(method: string, params: object = {}): Promise<T> {
    try {
      const { cdp, ready } = this.open();
      await ready;
      return await cdp.send<T>(method, params);
    } catch {
      throw new Error(`The browser did not answer ${method}.`);
    }
  }

  /** A blank page nobody sees: the protocol answers for the cookies of a page's session only. */
  private open() {
    if (this.keeper !== undefined && !this.keeper.view.webContents.isDestroyed()) return this.keeper;
    const webPreferences: WebPreferences = { partition: PARTITION };
    guard(webPreferences);
    const view = new WebContentsView({ webPreferences });
    const ready = view.webContents.loadURL("about:blank");
    // Whoever asks through it hears of a failure.
    ready.catch(() => {});
    return this.keepIn(view, ready);
  }

  private keepIn(view: WebContentsView, ready: Promise<void>) {
    const { webContents: contents } = view;
    const life = this.shell.life.part();
    const cdp = new Cdp(contents, life);
    cdp.hold();
    const heard = life.to(contents);
    heard.once("render-process-gone", () => {
      if (this.keeper?.view === view) this.dismiss();
    });
    heard.once("destroyed", () => life.end());
    return (this.keeper = { view, cdp, ready });
  }

  private dismiss() {
    const contents = this.keeper?.view.webContents;
    this.keeper = undefined;
    if (contents !== undefined && !contents.isDestroyed()) contents.close();
  }
}
