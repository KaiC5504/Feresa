import { randomUUID } from "node:crypto";
import { setTimeout as sleep } from "node:timers/promises";
import { type Input, session, type Session, type WebContents, webContents, type WebPreferences } from "electron";
import type { PageAction, PageState } from "../src/browser/shell";
import { Cdp } from "./cdp";
import { native } from "./native";
import type { Commands, Shell } from "./shell";
import { openChromiumsTools } from "./tools";

export const PARTITION = "persist:pages";
/** A page that hangs gives no picture. */
export const STILL_WITHIN = 300;
/** With Ctrl, Feresa's own also while a page has the keyboard; the second list with Shift too. */
const KEYS = new Set(["KeyT", "KeyW", "KeyL", "KeyF", "KeyN", "KeyB", "Tab", "Backquote"]);
const SHIFTED_KEYS = new Set(["KeyB", "Tab"]);

export type Page = {
  id: string;
  contents: WebContents;
  cdp: Cdp;
  /** Claude works in it. */
  claude: boolean;
  /** What Claude's tools keep of it. `presses`: the key that comes is Claude's. */
  work: { turn: number; nextRef: number; pictureScale?: number; release?: () => void; presses?: boolean };
  state(): PageState;
  /** Tells the interface how it is now. */
  tell(): void;
};

/** What a page may be made with, whatever the interface asked for. */
export function guard(preferences: WebPreferences) {
  delete preferences.preload;
  Object.assign(preferences, {
    nodeIntegration: false,
    nodeIntegrationInSubFrames: false,
    contextIsolation: true,
    sandbox: true,
    webSecurity: true,
    webviewTag: false,
  });
}

/** The page tabs. The interface makes each as a part of its own document; this drives what is in them. */
export class Pages {
  /** What Claude hears of in its next answer, if it works in that page. */
  toClaude: (page: Page, text: string) => void = () => {};
  private readonly pages = new Map<string, Page>();

  constructor(private readonly shell: Shell) {}

  find(id: string): Page | undefined {
    const page = this.pages.get(id);
    return page?.contents.isDestroyed() ? undefined : page;
  }

  get(id: string): Page {
    const page = this.find(id);
    if (page === undefined) throw new Error("This page is closed.");
    return page;
  }

  private started = false;
  private start(pages: Session) {
    if (this.started) return;
    this.started = true;
    pages.setPermissionRequestHandler((_contents, _permission, answer) => answer(false));
    pages.setPermissionCheckHandler(() => false);
    pages.on("will-download", (event, item) => {
      event.preventDefault();
      this.shell.emit("feresa://browser/notice", `${item.getFilename()} was not downloaded.`);
    });
  }

  private attach(id: string, number: number) {
    const contents = webContents.fromId(number);
    if (contents?.getType() !== "webview" || contents.hostWebContents !== this.shell.window?.webContents) throw new Error("That is not a page.");
    this.start(session.fromPartition(PARTITION));
    let icon: string | undefined;
    let failed = false;
    let gone = false;
    const state = (): PageState => ({
      id,
      url: contents.getURL(),
      title: contents.getTitle(),
      ...(icon === undefined ? {} : { icon }),
      loading: contents.isLoading(),
      can_go_back: contents.navigationHistory.canGoBack(),
      can_go_forward: contents.navigationHistory.canGoForward(),
      zoom: contents.getZoomFactor(),
      full_screen: false,
      gone,
      ...(failed ? { failed: true as const } : {}),
      ...(page.claude ? { holds: "claude" as const } : {}),
    });
    const tell = () => {
      if (!contents.isDestroyed()) this.shell.emit("feresa://browser/state", state());
    };
    const page: Page = { id, contents, cdp: new Cdp(contents), claude: false, work: { turn: 0, nextRef: 1 }, state, tell };
    this.pages.set(id, page);
    contents.on("did-start-navigation", ({ isMainFrame, isSameDocument }) => {
      if (!isMainFrame || isSameDocument) return;
      failed = false;
      gone = false;
      icon = undefined;
    });
    contents.on("did-start-loading", tell);
    contents.on("did-stop-loading", tell);
    contents.on("did-navigate", tell);
    contents.on("did-navigate-in-page", tell);
    contents.on("page-title-updated", tell);
    contents.on("did-fail-load", (_event, code, _text, _url, isMainFrame) => {
      const ABORTED = -3;
      if (!isMainFrame || code === ABORTED) return;
      failed = true;
      tell();
    });
    contents.on("render-process-gone", () => {
      gone = true;
      tell();
    });
    contents.on("page-favicon-updated", (_event, [address]) => {
      if (address === undefined) return;
      const url = contents.getURL();
      void contents.session
        .fetch(address)
        .then(async (answer) => {
          const type = answer.headers.get("content-type") ?? "";
          const bytes = Buffer.from(await answer.arrayBuffer());
          if (!type.startsWith("image/") || bytes.length > 256 * 1024 || contents.isDestroyed() || contents.getURL() !== url) return;
          icon = `data:${type};base64,${bytes.toString("base64")}`;
          tell();
        })
        .catch(() => {});
    });
    contents.setWindowOpenHandler(({ url, disposition }) => {
      // A script's own `file:` never comes this far; one here was dropped on the page, or opened from a local one.
      if (/^(https?|file):/.test(url)) {
        this.shell.emit("feresa://browser/opened", { id: randomUUID(), opener: id, url, behind: disposition === "background-tab" });
      }
      return { action: "deny" };
    });
    contents.on("before-input-event", (event, input) => {
      if (input.type !== "keyDown" || page.work.presses || !isFeresas(input)) return;
      event.preventDefault();
      this.shell.emit("feresa://browser/key", { page: id, code: input.code, ctrl: input.control, shift: input.shift, alt: input.alt });
    });
    contents.on("input-event", (_event, input) => {
      if (input.type === "mouseDown") this.shell.emit("feresa://browser/pressed", null);
    });
    contents.removeAllListeners("-run-dialog" as never);
    contents.once("destroyed", () => this.pages.delete(id));
  }

  private async go(id: string, url: string) {
    // It resolves once loaded, and a page that fails says so by its own event.
    void this.get(id).contents.loadURL(url).catch(() => {});
  }

  private act(id: string, action: PageAction) {
    const { contents } = this.get(id);
    const zoomed = (by: number) => contents.setZoomLevel(contents.getZoomLevel() + by);
    switch (action) {
      case "back":
        return contents.navigationHistory.goBack();
      case "forward":
        return contents.navigationHistory.goForward();
      case "reload":
        return contents.reload();
      case "hard_reload":
        return contents.reloadIgnoringCache();
      case "stop":
        return contents.stop();
      case "devtools":
        return openChromiumsTools(contents, this.shell);
      case "zoom_in":
        zoomed(0.5);
        break;
      case "zoom_out":
        zoomed(-0.5);
        break;
      case "zoom_reset":
        contents.setZoomLevel(0);
    }
    this.get(id).tell();
  }

  private async still(id: string): Promise<string | null> {
    const picture = this.get(id).contents.capturePage();
    const image = await Promise.race([picture.catch(() => undefined), sleep(STILL_WITHIN)]);
    return image === undefined || image.isEmpty() ? null : `data:image/jpeg;base64,${image.toJPEG(80).toString("base64")}`;
  }

  readonly commands: Commands = {
    browser_attach: ({ id, contents }: { id: string; contents: number }) => this.attach(id, contents),
    browser_open: async ({ id, address }: { id: string; address: string }) =>
      this.go(id, (await native.addressWritten("", address)) ?? (await native.addressTyped(address))),
    browser_go: async ({ id, typed }: { id: string; typed: string }) => this.go(id, await native.addressTyped(typed)),
    browser_act: ({ id, action }: { id: string; action: PageAction }) => this.act(id, action),
    browser_close: ({ id }: { id: string }) => void this.pages.delete(id),
    browser_still: ({ id }: { id: string }) => this.still(id),
    browser_local_pages: ({ workdir, paths }: { workdir: string; paths: string[] }) => native.localPages(workdir, paths),
    browser_permissions: () => [],
    browser_downloads: () => [],
    browser_forget_downloads: () => undefined,
    browser_settle: () => ({}),
  };
}

function isFeresas({ code, control, shift, alt }: Input): boolean {
  // Alt Gr is Ctrl and Alt together, and types a character.
  return control && !alt && (shift ? SHIFTED_KEYS : KEYS).has(code);
}
