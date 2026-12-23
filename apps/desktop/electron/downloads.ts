import { type DownloadItem, session, type Session, shell as system, type WebContents } from "electron";
import type { Download } from "../src/browser/shell";
import { nativeAs } from "./native";
import type { OpenPage } from "./pages/page";
import { PARTITION } from "./pages";
import type { Commands, Shell } from "./shell";

const RESTS_WITHIN = 1_000;

type State = "running" | "paused" | "finished" | "cancelled" | "stopped";

interface DownloadsNative {
  downloadsOpen(folder: string, userAgent: string): void;
  /** Null when the owner was told already why not. Throws for a page that may start no more. */
  downloadStart(starting: {
    page: string;
    host: string;
    url: string;
    addresses: string[];
    from: string | null;
    isTop: boolean;
    total: number;
    name: string;
  }): { id: string; file: string } | null;
  downloadTold(id: string, progress: { received: number; total: number; canResume: boolean; state: State }): void;
  downloadCookies(ask: number, all: { cookies: object[] }): void;
  downloadHolds(page: string): boolean;
  downloadsList(): Promise<Download[]>;
  downloadAct(id: string, action: "pause" | "resume" | "cancel"): Promise<void>;
  downloadFile(id: string): Promise<string>;
  downloadsForget(): Promise<void>;
  downloadsRest(within: number): Promise<void>;
}
const rust = nativeAs<DownloadsNative>();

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

  constructor(
    private readonly shell: Shell,
    private readonly folder: string,
    private readonly knows: Knows,
  ) {
    shell.on<Download>("downloads/told", (download) => {
      shell.emit("feresa://browser/download", download);
      const page = knows.find(download.page);
      if (page !== undefined) {
        page.downloading = rust.downloadHolds(page.id);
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
      rust.downloadCookies(ask, { cookies: all.map(({ name, value, path, sameSite }) => ({ name, value, path, sameSite: SAME_SITE[sameSite] })) });
    });
  }

  /** Not before Electron is ready, which the session needs. Only the first call counts. */
  private open() {
    rust.downloadsOpen(this.folder, session.fromPartition(PARTITION).getUserAgent());
  }

  listen(pages: Session) {
    this.open();
    pages.on("will-download", (event, item, contents) => this.starting(event, item, contents));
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
      begun = rust.downloadStart({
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
    this.items.set(id, item);
    item.on("updated", (_event, state) => this.tell(id, item, state === "interrupted" ? "stopped" : undefined));
    item.once("done", (_event, state) => {
      this.items.delete(id);
      this.tell(id, item, state === "completed" ? "finished" : state === "cancelled" ? "cancelled" : "stopped", false);
    });
  }

  private tell(id: string, item: DownloadItem, state: State = item.isPaused() ? "paused" : "running", canResume = item.canResume()) {
    rust.downloadTold(id, { received: item.getReceivedBytes(), total: item.getTotalBytes(), canResume, state });
  }

  /** Before an exit, so that each can go on where it was. */
  rest() {
    return rust.downloadsRest(RESTS_WITHIN);
  }

  private async show(id: string, action: "open" | "show") {
    const file = await rust.downloadFile(id);
    if (action === "show") return system.showItemInFolder(file);
    const why = await system.openPath(file);
    if (why !== "") throw new Error(`The file was not opened: ${why}`);
  }

  readonly commands: Commands = {
    browser_downloads: () => {
      this.open();
      return rust.downloadsList();
    },
    browser_download_act: ({ id, action }: { id: string; action: "pause" | "resume" | "cancel" | "open" | "show" }) => {
      this.open();
      return action === "open" || action === "show" ? this.show(id, action) : rust.downloadAct(id, action);
    },
    browser_forget_downloads: () => {
      this.open();
      return rust.downloadsForget();
    },
  };
}
