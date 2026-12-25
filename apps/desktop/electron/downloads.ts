import { type DownloadItem, session, type Session, shell as system, type WebContents } from "electron";
import type { Download } from "../src/browser/shell";
import type { DownloadsNative, DownloadState as State, KeptPages } from "./kept";
import { nativeAs } from "./native";
import type { OpenPage } from "./pages/page";
import { PARTITION } from "./pages";
import type { Commands, Shell } from "./shell";

const RESTS_WITHIN = 1_000;

const own = nativeAs<DownloadsNative>();

const SAME_SITE = { no_restriction: "None", lax: "Lax", strict: "Strict", unspecified: undefined };

type Knows = {
  pageOf(contents: WebContents | null): OpenPage | undefined;
  find(id: string): OpenPage | undefined;
  toClaude(page: OpenPage, text: string): void;
  closeItself(page: OpenPage): void;
  notice(text: string): void;
};

/** Chromium's own downloads, which the list in `crates/shell` drives, with Feresa's faster downloader beside them. */
export class Downloads {
  private readonly items = new Map<string, DownloadItem>();
  /** The module of an earlier program for as long as something is under way there. */
  private rust: DownloadsNative;
  private isOpen: boolean;

  constructor(
    private readonly shell: Shell,
    private readonly folder: string,
    private readonly knows: Knows,
    kept?: KeptPages["downloads"],
  ) {
    this.rust = kept?.rust ?? own;
    this.isOpen = kept?.isOpen ?? false;
    for (const [id, item] of kept?.items ?? []) this.listenTo(id, item);
    shell.on<Download>("downloads/told", (download) => {
      shell.emit("feresa://browser/download", download);
      const page = knows.find(download.page);
      if (page !== undefined) {
        page.downloading = this.rust.downloadHolds(page.id);
        page.changed();
      }
    });
    shell.on<string>("downloads/said", (text) => shell.emit("feresa://browser/notice", text));
    shell.on<{ id: string; wanted: "pause" | "resume" | "cancel" }>("downloads/wanted", ({ id, wanted }) => {
      const item = this.items.get(id);
      if (item === undefined) return;
      item[wanted]();
      if (wanted !== "cancel") this.tell(id, item);
    });
    shell.on<{ ask: number; url: string }>("downloads/cookies", async ({ ask, url }) => {
      const all = await session.fromPartition(PARTITION).cookies.get({ url });
      this.rust.downloadCookies(ask, { cookies: all.map(({ name, value, path, sameSite }) => ({ name, value, path, sameSite: SAME_SITE[sameSite] })) });
    });
  }

  /** Not before Electron is ready, which the session needs. Only the first call counts. */
  private open() {
    this.isOpen = true;
    this.rust.downloadsOpen(this.folder, session.fromPartition(PARTITION).getUserAgent());
  }

  keep(): KeptPages["downloads"] {
    return { items: this.items, rust: this.rust, isOpen: this.isOpen };
  }

  isWith(native: DownloadsNative) {
    return this.rust === native;
  }

  /** The list goes over by its file, so only one module may have it at a time. */
  takeOver() {
    if (this.rust === own || this.rust.downloadsAtWork()) return;
    if (this.isOpen) this.rust.downloadsEnd();
    this.rust = own;
    if (this.isOpen) this.open();
  }

  listen(pages: Session) {
    this.open();
    this.shell.life.to(pages).on("will-download", (event, item, contents) => this.starting(event, item, contents));
  }

  private starting(event: Electron.Event, item: DownloadItem, contents: WebContents) {
    const page = this.knows.pageOf(contents);
    if (page === undefined) return event.preventDefault();
    // A link that opens a new page for its file leaves that page empty.
    const isEmpty = page.isForAFile;
    const opener = isEmpty && page.opener?.alive ? page.opener : undefined;
    const shows = opener ?? page;
    const asked = item.getURL();
    const way = page.trips.wayTo(asked);
    let begun: { id: string; file: string } | null = null;
    try {
      begun = this.rust.downloadStart({
        page: shows.id,
        host: page.id,
        // One that carries its whole file is as long as that file.
        url: asked.startsWith("data:") ? "data:" : asked,
        addresses: way.addresses,
        from: shows.trips.sender(shows.shown),
        isTop: way.isTop,
        total: item.getTotalBytes(),
        name: item.getFilename(),
      });
      if (begun !== null) this.knows.toClaude(shows, `It started a download: ${item.getFilename()}, into ${this.shell.program.downloads}.`);
    } catch (error) {
      this.knows.notice((error as Error).message);
    }
    if (begun === null) event.preventDefault();
    else this.follow(begun.id, item, begun.file);
    if (!isEmpty) return;
    if (opener !== undefined) this.knows.closeItself(page);
    else {
      // Its address would download the file again whenever the page is opened again.
      page.asked = undefined;
      page.stayBlank(false);
    }
  }

  private follow(id: string, item: DownloadItem, file: string) {
    item.setSavePath(file);
    this.listenTo(id, item);
  }

  private listenTo(id: string, item: DownloadItem) {
    this.items.set(id, item);
    const life = this.shell.life.part();
    const heard = life.to(item);
    heard.on("updated", (_event, state) => this.tell(id, item, state === "interrupted" ? "stopped" : undefined));
    heard.once("done", (_event, state) => {
      life.end();
      this.items.delete(id);
      this.tell(id, item, state === "completed" ? "finished" : state === "cancelled" ? "cancelled" : "stopped", false);
    });
  }

  private tell(id: string, item: DownloadItem, state: State = item.isPaused() ? "paused" : "running", canResume = item.canResume()) {
    this.rust.downloadTold(id, { received: item.getReceivedBytes(), total: item.getTotalBytes(), canResume, state });
  }

  /** Before an exit, so that each can go on where it was. */
  rest() {
    return this.rust.downloadsRest(RESTS_WITHIN);
  }

  private async show(id: string, action: "open" | "show") {
    const file = await this.rust.downloadFile(id);
    if (action === "show") return system.showItemInFolder(file);
    const why = await system.openPath(file);
    if (why !== "") throw new Error(`The file was not opened: ${why}`);
  }

  readonly commands: Commands = {
    browser_downloads: () => {
      this.open();
      return this.rust.downloadsList();
    },
    browser_download_act: ({ id, action }: { id: string; action: "pause" | "resume" | "cancel" | "open" | "show" }) => {
      this.open();
      return action === "open" || action === "show" ? this.show(id, action) : this.rust.downloadAct(id, action);
    },
    browser_forget_downloads: () => {
      this.open();
      return this.rust.downloadsForget();
    },
  };
}
