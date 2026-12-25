import { createSignal, onCleanup } from "solid-js";
import type { Pages } from "./pages";

/** How long a page may go on in the window from before an update, and in its old browser. */
export const STAYS_MS = 3 * 24 * 60 * 60_000;
const LOOK_EVERY_MS = 2_000;

/**
 * Brings the web pages over from the window that an update left them in, once that takes nothing from the owner: no page
 * is in front or holds anything. Call inside a reactive root.
 */
export function createHomecoming(pages: Pages, isQuiet: () => boolean, now: () => number = Date.now) {
  const [isOverdue, setOverdue] = createSignal(false);
  let coming = false;

  const mayCome = () => pages.front() === undefined && pages.holding().length === 0 && isQuiet();

  async function come(anyway: boolean) {
    if (coming) return;
    coming = true;
    try {
      await pages.comeHome(anyway, mayCome);
    } finally {
      coming = false;
      if (!pages.areElsewhere()) setOverdue(false);
    }
  }

  const timer = setInterval(() => {
    if (!pages.areElsewhere()) return;
    setOverdue(now() - pages.elsewhereSince() > STAYS_MS);
    if (!mayCome()) return;
    void come(false).catch((error: unknown) => console.warn("the pages stay in the window from before the update", error));
  }, LOOK_EVERY_MS);
  onCleanup(() => clearInterval(timer));

  return {
    /** The page in front has been in the older window for too long, and is to be opened anew. */
    isOverdue,
    reload: () => come(true),
  };
}

export type Homecoming = ReturnType<typeof createHomecoming>;
