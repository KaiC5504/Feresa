import { dropCarried, leaveCarried } from "./carry";

/** Starts the interface in `#root` and answers with what takes it away, with all it listens to. */
export type Start = () => Promise<() => void>;

/** Every build has to know this place: the interface that runs starts the next one by it. */
type Place = { start?: Start; end?: () => void; shows?: () => void; swaps?: true };
const place = ((globalThis as { feresaInterface?: Place }).feresaInterface ??= {});

/** What the window does for a swap. */
export interface Swapping {
  /** The interface as it shows now, a data: URL; undefined while nobody can see the window. */
  picture(): Promise<string | undefined>;
  /** Keeps what the window tells the interface until `listens`. */
  hold(): Promise<void>;
  listens(): Promise<void>;
  /** From here on the window gives out the new files. */
  takeIn(): Promise<void>;
  /** How it ended; without `shows` the interface from before comes back. */
  swapped(shows: boolean): Promise<void>;
}

/** An interface still loading by then shows as it is. */
const SHOWS_WITHIN = 8_000;
const COMPOSER = ".app-chat .composer-input";

/** For the interface's own script, once it has loaded. */
export function begin(start: Start) {
  place.start = start;
  if (place.swaps) return;
  void start().then((end) => {
    place.end = end;
  });
}

/** The content is on the screen. */
export const interfaceShows = () => place.shows?.();

const twoFrames = () =>
  document.hidden ? Promise.resolve() : new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve())));

/** Lies over the interface and under the web pages, which go on as they are. */
async function coverWith(src: string | undefined): Promise<() => void> {
  if (src === undefined) return () => {};
  const root = document.getElementById("root")!;
  const cover = new Image();
  cover.src = src;
  cover.alt = "";
  cover.style.cssText = "position:fixed;inset:0;z-index:2;width:100vw;height:100vh";
  if (!(await cover.decode().then(() => true, () => false))) return () => {};
  // Nothing in it lies over the picture then.
  root.style.isolation = "isolate";
  document.body.append(cover);
  await twoFrames();
  return () => {
    cover.remove();
    root.style.isolation = "";
  };
}

const sheets = () => [...document.head.querySelectorAll<HTMLLinkElement>('link[rel="stylesheet"]')];

/** The new interface's script, and which styles it needs, now in place. */
async function loadNext(): Promise<{ script: string; needs: Set<string> }> {
  const answer = await fetch("/", { cache: "no-store" });
  if (!answer.ok) throw new Error("The new interface is not there.");
  const next = new DOMParser().parseFromString(await answer.text(), "text/html");
  const script = next.querySelector<HTMLScriptElement>('script[type="module"][src]')?.getAttribute("src");
  if (!script) throw new Error("The new interface has no script.");
  const known = new Set(sheets().map((sheet) => sheet.href));
  const needs = new Set<string>();
  await Promise.all(
    [...next.querySelectorAll('link[rel="stylesheet"]')].map((of) => {
      const sheet = document.createElement("link");
      sheet.rel = "stylesheet";
      sheet.href = of.getAttribute("href")!;
      needs.add(sheet.href);
      if (known.has(sheet.href)) return undefined;
      return new Promise<void>((resolve, reject) => {
        sheet.onload = () => resolve();
        sheet.onerror = () => reject(new Error("The new interface's styles did not load."));
        document.head.append(sheet);
      });
    }),
  );
  return { script: new URL(script, document.baseURI).href, needs };
}

/** Puts the cursor back where the owner was typing a message. */
function keepCursor(): () => void {
  const box = document.activeElement;
  if (!(box instanceof HTMLTextAreaElement) || !box.matches(COMPOSER)) return () => {};
  const { selectionStart, selectionEnd, value } = box;
  return () => {
    const now = document.querySelector<HTMLTextAreaElement>(COMPOSER);
    if (now === null || now.value !== value) return;
    now.focus({ preventScroll: true });
    now.setSelectionRange(selectionStart, selectionEnd);
  };
}

/**
 * Puts the interface the window now has in place of this one, without a new document: the web pages are elements of
 * this one and would end with it. `handOver` comes last before this one goes, and calls it all off by throwing.
 */
export async function swapInterface(window: Swapping, handOver: () => Promise<void>) {
  // Without a picture the change is seen, which is no reason to stop it.
  const uncover = await coverWith(await window.picture().catch(() => undefined));
  try {
    await window.hold();
    await handOver();
  } catch (error) {
    await window.listens();
    uncover();
    throw error;
  }
  const before = place.start!;
  const styles = sheets();
  const script = document.querySelector<HTMLScriptElement>('script[type="module"][src]');
  const own = script?.src;
  const putCursor = keepCursor();
  let leaveAgain = () => {};
  place.swaps = true;
  try {
    leaveAgain = leaveCarried();
    place.end?.();
    delete place.end;
    await window.takeIn();
    const { script: next, needs } = await loadNext();
    if (next !== own) {
      await import(/* @vite-ignore */ next);
      if (place.start === before) throw new Error("The new interface did not start.");
      for (const sheet of styles) if (!needs.has(sheet.href)) sheet.remove();
      if (script !== null) script.src = next;
    }
    const shown = new Promise<void>((resolve) => {
      place.shows = resolve;
    });
    place.end = await place.start!();
    await window.listens();
    await Promise.race([shown, new Promise((resolve) => setTimeout(resolve, SHOWS_WITHIN))]);
    putCursor();
    await window.swapped(true);
  } catch (error) {
    console.error("the new interface did not start", error);
    // It can fail with the window's program after it has started, and two of them would both put in the next update.
    try {
      place.end?.();
    } catch (failure) {
      console.error("the new interface did not end", failure);
    }
    await window.swapped(false).catch(() => {});
    for (const sheet of sheets()) if (!styles.includes(sheet)) sheet.remove();
    document.head.append(...styles);
    place.start = before;
    leaveAgain();
    try {
      place.end = await before();
    } finally {
      await window.listens();
    }
  } finally {
    delete place.swaps;
    delete place.shows;
    dropCarried();
    uncover();
  }
}
