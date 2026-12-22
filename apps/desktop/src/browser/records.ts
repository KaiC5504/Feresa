import { createSignal } from "solid-js";
import type { Connection } from "../client/connection";
import type { Bookmark } from "../protocol/Bookmark";
import type { DownloadRecord } from "../protocol/DownloadRecord";

/** What the core keeps of the browser. A core without these methods has kept nothing. */
export function createRecords(conn: Connection) {
  const [bookmarks, setBookmarks] = createSignal<Bookmark[]>([]);
  const orNone = <T>(call: Promise<T[]>): Promise<T[]> => call.catch(() => []);
  const quietly = (call: Promise<unknown>) => void call.catch(() => {});

  return {
    /** Oldest first. */
    bookmarks,
    loadBookmarks: async () => void setBookmarks(await orNone(conn.request("browser.bookmarks", {}))),
    async setBookmark(url: string, title: string, on: boolean) {
      const now = await conn.request("browser.set_bookmark", { url, title, on });
      setBookmarks(now);
      if (on && !now.some((bookmark) => bookmark.url === url)) throw new Error("An address like this one cannot be kept.");
    },
    visit: (url: string, title: string) => quietly(conn.request("browser.visit", { url, title })),
    /** The page last visited there has another title now. */
    retitle: (url: string, title: string) => quietly(conn.request("browser.visit", { url, title, retitles: true })),
    history: (limit: number, query = "", before_ms?: number) =>
      orNone(
        conn.request("browser.history", {
          limit,
          ...(query === "" ? {} : { query }),
          ...(before_ms === undefined ? {} : { before_ms }),
        }),
      ),
    suggest: (query: string, limit: number) => orNone(conn.request("browser.suggest", { query, limit })),
    forgetPage: async (url: string) => void (await conn.request("browser.forget", { url })),
    /** All history, and the list of downloads with it. */
    forgetAll: async () => void (await conn.request("browser.forget", {})),
    downloads: () => orNone(conn.request("browser.downloads", {})),
    addDownload: (download: DownloadRecord) => quietly(conn.request("browser.add_download", download)),
  };
}

export type Records = ReturnType<typeof createRecords>;
