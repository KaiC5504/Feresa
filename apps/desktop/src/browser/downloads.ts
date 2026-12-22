import { batch, createMemo, createSignal, onCleanup } from "solid-js";
import type { DownloadRecord } from "../protocol/DownloadRecord";
import type { Records } from "./records";
import type { BrowserShell, Download } from "./shell";

/** A download as the list shows it; the core keeps no size, and the shell not when one from before a restart began. */
export type ListedDownload = Pick<Download, "id" | "url" | "path" | "state"> &
  Partial<Pick<Download, "received" | "total" | "speed">> & { started_ms?: number };
type LiveDownload = Download & { started_ms?: number };

export const goesOn = (download: Pick<Download, "state">) => download.state === "running" || download.state === "paused";

/** Joins the shell's downloads with the ones the core keeps, and keeps each there once it ends. */
export function createDownloads(shell: BrowserShell, records: Records) {
  const [live, setLive] = createSignal<ReadonlyMap<string, LiveDownload>>(new Map());
  const [ended, setEnded] = createSignal<DownloadRecord[]>([]);
  /** The cards to show, newest first; closing one lets it come back when its download ends. */
  const [cards, setCards] = createSignal<string[]>([]);
  const hide = (id: string) => setCards((all) => all.filter((other) => other !== id));

  onCleanup(
    shell.onDownload((download) => {
      const before = live().get(download.id);
      const { id, url, path, state } = download;
      const justEnded = !goesOn(download) && before?.state !== state;
      const known = before === undefined ? Date.now() : before.started_ms;
      const started_ms = goesOn(download) ? known : (known ?? Date.now());
      batch(() => {
        setLive((all) => new Map(all).set(id, { ...download, started_ms }));
        if (state === "cancelled") hide(id);
        else if (before === undefined || justEnded) setCards((all) => (all.includes(id) ? all : [id, ...all]));
      });
      if (state !== "running" && state !== "paused" && justEnded)
        records.addDownload({ id, url, path, started_ms: started_ms ?? Date.now(), state });
    }),
  );

  const list = createMemo<ListedDownload[]>(() => {
    const byId = new Map<string, ListedDownload>(ended().map((download) => [download.id, download]));
    for (const download of live().values()) byId.set(download.id, download);
    return [...byId.values()].sort((a, b) => Number(goesOn(b)) - Number(goesOn(a)) || (b.started_ms ?? 0) - (a.started_ms ?? 0));
  });

  return {
    of: (id: string) => live().get(id),
    /** Those the shell told of. */
    told: () => live().values(),
    cards,
    hide,
    /** Unfinished ones first, then newest first. */
    list,
    async load() {
      const [unfinished, kept] = await Promise.all([shell.downloads().catch(() => []), records.downloads()]);
      batch(() => {
        setEnded(kept);
        // One the window has heard of since is newer than this answer.
        setLive((all) => {
          const older = unfinished.filter(({ id }) => !all.has(id));
          return new Map([...all, ...older.map((download) => [download.id, download] as const)]);
        });
      });
    },
    /** The shell keeps a record of its own; while it still has one, the list stays too. */
    async forgetEnded() {
      await shell.forgetDownloads();
      batch(() => {
        setEnded([]);
        setLive((all) => new Map([...all].filter(([, download]) => goesOn(download))));
        setCards((all) => all.filter((id) => live().has(id)));
      });
    },
    act: (id: string, action: Parameters<BrowserShell["downloadAct"]>[1]) => shell.downloadAct(id, action),
  };
}

export type Downloads = ReturnType<typeof createDownloads>;
