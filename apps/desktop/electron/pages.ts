import { randomUUID } from "node:crypto";
import { setTimeout as sleep } from "node:timers/promises";
import { type Input, session, type Session, type WebContents, webContents, type WebPreferences } from "electron";
import type { PageTask } from "../src/protocol/PageTask";
import type { PageAction, PageState } from "../src/browser/shell";
import { localPage, read, written } from "./address";
import { use } from "./hand";

export const PARTITION = "persist:pages";
const PICTURE_EVERY = 300;
const PICTURE_SIDE = 640;
const STILL_WITHIN = 300;
/** With Ctrl, Feresa's own also while a page has the keyboard; the second list with Shift too. */
const KEYS = new Set(["KeyT", "KeyW", "KeyL", "KeyF", "KeyN", "KeyB", "Tab", "Backquote"]);
const SHIFTED_KEYS = new Set(["KeyB", "Tab"]);

type Emit = (event: string, payload: unknown) => void;

export type Page = {
  id: string;
  contents: WebContents;
  work: { on: boolean; turn: number; nextRef: number; pictureScale?: number };
  state(): PageState;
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
  private readonly pages = new Map<string, Page>();
  private pictured: string | undefined;

  constructor(
    private readonly emit: Emit,
    private readonly owner: () => WebContents | undefined,
  ) {}

  private get(id: string): Page {
    const page = this.pages.get(id);
    if (page === undefined || page.contents.isDestroyed()) throw new Error("This page is closed.");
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
      this.emit("feresa://browser/notice", `${item.getFilename()} was not downloaded.`);
    });
  }

  private attach(id: string, number: number) {
    const contents = webContents.fromId(number);
    if (contents?.getType() !== "webview" || contents.hostWebContents !== this.owner()) throw new Error("That is not a page.");
    this.start(session.fromPartition(PARTITION));
    let icon: string | undefined;
    let failed = false;
    let gone = false;
    const page: Page = {
      id,
      contents,
      work: { on: false, turn: 0, nextRef: 1 },
      state: () => ({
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
        ...(page.work.on ? { holds: "claude" as const } : {}),
      }),
    };
    this.pages.set(id, page);
    const tell = () => {
      if (!contents.isDestroyed()) this.emit("feresa://browser/state", page.state());
    };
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
      if (/^https?:/.test(url)) {
        this.emit("feresa://browser/opened", { id: randomUUID(), opener: id, url, behind: disposition === "background-tab" });
      }
      return { action: "deny" };
    });
    contents.on("before-input-event", (event, input) => {
      if (input.type !== "keyDown" || !isFeresas(input)) return;
      event.preventDefault();
      this.emit("feresa://browser/key", { page: id, code: input.code, ctrl: input.control, shift: input.shift, alt: input.alt });
    });
    contents.on("input-event", (_event, input) => {
      if (input.type === "mouseDown") this.emit("feresa://browser/pressed", null);
    });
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
        return contents.openDevTools({ mode: "detach" });
      case "zoom_in":
        zoomed(0.5);
        break;
      case "zoom_out":
        zoomed(-0.5);
        break;
      case "zoom_reset":
        contents.setZoomLevel(0);
    }
    this.emit("feresa://browser/state", this.get(id).state());
  }

  private async still(id: string): Promise<string | null> {
    const picture = this.get(id).contents.capturePage();
    const image = await Promise.race([picture.catch(() => undefined), sleep(STILL_WITHIN)]);
    return image === undefined || image.isEmpty() ? null : `data:image/jpeg;base64,${image.toJPEG(80).toString("base64")}`;
  }

  private async show(id: string | undefined) {
    if (this.pictured === id) return;
    this.pictured = id;
    while (id !== undefined && this.pictured === id) {
      const page = this.pages.get(id);
      if (page === undefined || page.contents.isDestroyed()) return;
      const image = await Promise.race([page.contents.capturePage().catch(() => undefined), sleep(STILL_WITHIN)]);
      if (image !== undefined && !image.isEmpty() && this.pictured === id) {
        const { width, height } = image.getSize();
        const small = width > height ? { width: Math.min(width, PICTURE_SIDE) } : { height: Math.min(height, PICTURE_SIDE) };
        this.emit("feresa://browser/picture", { id, data: image.resize(small).toJPEG(60).toString("base64") });
      }
      await sleep(PICTURE_EVERY);
    }
  }

  readonly commands = {
    browser_attach: ({ id, contents }: { id: string; contents: number }) => this.attach(id, contents),
    browser_open: ({ id, address }: { id: string; address: string }) => this.go(id, written("", address) ?? read(address)),
    browser_go: ({ id, typed }: { id: string; typed: string }) => this.go(id, read(typed)),
    browser_act: ({ id, action }: { id: string; action: PageAction }) => this.act(id, action),
    browser_close: ({ id }: { id: string }) => void this.pages.delete(id),
    browser_still: ({ id }: { id: string }) => this.still(id),
    browser_local_pages: ({ workdir, paths }: { workdir: string; paths: string[] }) =>
      paths.map((path) => localPage(workdir, path) ?? null),
    browser_address: ({ workdir, written: address }: { workdir: string; written: string }) => {
      const url = written(workdir, address);
      if (url === undefined) throw new Error(`${address} is not the address of a page, or a file that is on this computer.`);
      return url;
    },
    browser_use: async ({ id, task }: { id: string; task: PageTask }) => {
      const page = this.get(id);
      page.work.on = true;
      return use(page, task, () => this.emit("feresa://browser/closed", id));
    },
    browser_rest: ({ id }: { id: string }) => {
      const page = this.pages.get(id);
      if (page === undefined) return;
      page.work.on = false;
      page.work.turn++;
      if (!page.contents.isDestroyed() && page.contents.debugger.isAttached()) page.contents.debugger.detach();
    },
    browser_picture: ({ id }: { id: string | null }) => void this.show(id ?? undefined),
    browser_clear_cookies: async ({ site }: { site: string | null }) => {
      await session.fromPartition(PARTITION).clearStorageData({ storages: ["cookies"], ...(site === null ? {} : { origin: site }) });
    },
    browser_permissions: () => [],
    browser_downloads: () => [],
    browser_forget_downloads: () => undefined,
    browser_settle: () => ({}),
    browser_tools: () => undefined,
  };
}

function isFeresas({ code, control, shift, alt }: Input): boolean {
  // Alt Gr is Ctrl and Alt together, and types a character.
  return control && !alt && (shift ? SHIFTED_KEYS : KEYS).has(code);
}
