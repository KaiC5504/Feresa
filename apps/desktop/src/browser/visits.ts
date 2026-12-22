import { createEffect, createMemo, on, onCleanup } from "solid-js";
import type { Pages } from "./pages";
import type { Pictures } from "./pictures";
import type { Records } from "./records";
import type { BrowserShell } from "./shell";
import { isLocal, pageOf, siteOf } from "./site";

/** Long enough for a page's title to follow its address, and for a redirect to move on. */
const VISIT_MS = 500;
/** Many pages set their title late by script. The waits after the visit, for one write each at most. */
const LATE_TITLE_MS = [1500, 8000];
/** Long enough for a page to have drawn what it loads after itself. */
const PICTURE_MS = 1500;
const PICTURE_W = 480;

async function scaled(src: string): Promise<string | undefined> {
  const image = new Image();
  image.src = src;
  await image.decode();
  const canvas = document.createElement("canvas");
  canvas.width = PICTURE_W;
  canvas.height = Math.round((PICTURE_W * image.naturalHeight) / image.naturalWidth);
  canvas.getContext("2d")?.drawImage(image, 0, 0, canvas.width, canvas.height);
  return canvas.toDataURL("image/jpeg", 0.8);
}

/** Keeps each page the owner opens in the history, its site's icon, and a picture of their own pages. */
export function keepVisits(shell: BrowserShell, pages: Pages, records: Records, pictures: Pictures) {
  /** The address each page was last kept at, or is about to be. */
  const kept = new Map<string, { url: string; timer: ReturnType<typeof setTimeout> }>();
  const drop = (id: string) => {
    clearTimeout(kept.get(id)?.timer);
    kept.delete(id);
  };
  const keep = (id: string, url: string) => {
    const waits = [VISIT_MS, ...LATE_TITLE_MS];
    let title: string | undefined;
    const next = () => {
      const wait = waits.shift();
      if (wait !== undefined) kept.set(id, { url, timer: setTimeout(write, wait) });
    };
    const write = () => {
      const now = pages.of(id)?.title ?? "";
      if (title === undefined) records.visit(url, now);
      else if (now !== title && now !== "") records.retitle(url, now);
      title = now;
      next();
    };
    next();
  };

  onCleanup(
    shell.onState(({ id, url, loading, gone, failed, icon }) => {
      if (pages.of(id) === undefined || loading || gone || failed || url === "") return drop(id);
      const site = siteOf(url);
      if (icon !== undefined && site !== undefined && pictures.icons.of(site) !== icon)
        void pictures.icons.keep(site, icon);
      if (kept.get(id)?.url === url) return;
      drop(id);
      keep(id, url);
    }),
  );
  onCleanup(shell.onClosed(drop));
  onCleanup(() => [...kept.keys()].forEach(drop));

  /** The owner's own page in front, once it has loaded; the shell cannot picture any other. */
  const drawn = createMemo(
    () => {
      const id = pages.front();
      const page = id === undefined ? undefined : pages.of(id);
      if (page === undefined || page.loading || page.gone || page.failed || page.full_screen) return undefined;
      if (pages.problem(page.id) !== undefined) return undefined;
      return isLocal(page.url) ? { id: page.id, url: pageOf(page.url) } : undefined;
    },
    undefined,
    { equals: (a, b) => a?.id === b?.id && a?.url === b?.url },
  );
  createEffect(
    on(drawn, (page) => {
      if (page === undefined) return;
      let left = false;
      const timer = setTimeout(async () => {
        if (document.visibilityState !== "visible") return;
        try {
          const still = await shell.still(page.id);
          const picture = still === undefined ? undefined : await scaled(still);
          if (picture !== undefined && !left) await pictures.stills.keep(page.url, picture);
        } catch {
          // Without a picture the card shows the site's icon.
        }
      }, PICTURE_MS);
      onCleanup(() => {
        left = true;
        clearTimeout(timer);
      });
    }),
  );
}
