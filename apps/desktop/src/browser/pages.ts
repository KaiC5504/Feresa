import { batch, createEffect, createMemo, createSignal, on, onCleanup, untrack } from "solid-js";
import { carriesTyped, carry } from "../shell/carry";
import { type AppState, messageOf } from "../state/app";
import { tabKey } from "../state/tabs";
import type { Handover, Holding } from "../state/update";
import { within } from "../state/within";
import { borrowsKeyboard, createCover } from "./cover";
import type { Area, BrowserShell, Download, PageAction, PageKey, PageSound, PageState } from "./shell";
import { fileName } from "./site";

/** What a key asks of the page in front; the rest are Feresa's own shortcuts. */
export function pageKey({ code, ctrl, shift, alt }: Omit<PageKey, "page">): PageAction | "address" | "find" | "tools" | "full" | undefined {
  if (alt) {
    if (ctrl || shift) return undefined;
    return code === "ArrowLeft" ? "back" : code === "ArrowRight" ? "forward" : undefined;
  }
  if (code === "F5") return ctrl || shift ? "hard_reload" : "reload";
  if (code === "KeyR" && ctrl) return shift ? "hard_reload" : "reload";
  if (code === "KeyL" && ctrl && !shift) return "address";
  if (code === "KeyF" && ctrl && !shift) return "find";
  if (ctrl && (code === "Equal" || code === "NumpadAdd")) return "zoom_in";
  if (ctrl && (code === "Minus" || code === "NumpadSubtract")) return "zoom_out";
  if (ctrl && !shift && (code === "Digit0" || code === "Numpad0")) return "zoom_reset";
  if (code === "F12" && !ctrl && !shift) return "tools";
  if (code === "F11" && !ctrl && !shift) return "full";
  return undefined;
}

const OWN_SOUND: PageSound = { muted: false, volume: 100 };

const sameArea = (a: Area | undefined, b: Area | undefined) =>
  a === b ||
  (a !== undefined &&
    b !== undefined &&
    a.x === b.x &&
    a.y === b.y &&
    a.width === b.width &&
    a.height === b.height &&
    a.radius === b.radius &&
    a.joined === b.joined &&
    a.screen === b.screen);

const wholeWindow = (): Area => ({ x: 0, y: 0, width: window.innerWidth, height: window.innerHeight, radius: 0 });

/** How far a page the shell was asked for has come, or why it could not be opened. */
type Life = "opening" | "open" | { problem: string };

/** Text in the address box in place of the page's address: being typed, or sent from the address `sentFrom`. */
type Draft = { text: string; sentFrom?: string };

/** What an update that changes the interface around the pages hands to the next one. */
type Kept = {
  states: Record<string, PageState>;
  made: ReadonlyMap<string, Life>;
  drafts: ReadonlyMap<string, Draft>;
  asked: Map<string, { address: string; typed: boolean }>;
  scrolls: Map<string, number>;
};

const opened = (id: string, url: string): PageState => ({
  id,
  url,
  title: "",
  loading: true,
  can_go_back: false,
  can_go_forward: false,
  zoom: 1,
  full_screen: false,
  gone: false,
});

/** How long a page waits to be made quieter; it is muted until then. */
const SOUND_MS = 2_000;
/** How long Quit waits to hear which downloads run. */
const DOWNLOADS_MS = 1_000;
/** What a restart ends: a paused one may stay as it is, to go on after it. */
const unfinished = ({ state, resumes }: Download) => state === "running" || (state === "paused" && !resumes);

/** A page that closed meanwhile refuses these calls, which leaves nothing to say to the owner. */
const quietly = (call: Promise<void>) => void call.catch(() => {});

/**
 * Keeps the shell's pages in step with the tabs: one is opened when its tab is first shown, shown
 * while it is in front, and closed with its tab. `handedOver` comes from the window before this one.
 * Call inside a reactive root.
 */
export function createPages(
  shell: BrowserShell | undefined,
  state: AppState,
  { scroll = {}, typed = {} }: Pick<Handover, "scroll" | "typed"> = {},
) {
  const kept = carry("pages", (): Kept => ({ states: states(), made: made(), drafts: drafts(), asked, scrolls }));
  const [states, setStates] = createSignal<Record<string, PageState>>(kept?.states ?? {});
  // One still on its way there is told of by its state from here on.
  const [made, setMade] = createSignal<ReadonlyMap<string, Life>>(
    new Map([...(kept?.made ?? [])].map(([id, life]) => [id, life === "opening" ? "open" : life])),
  );
  const [drafts, setDrafts] = createSignal<ReadonlyMap<string, Draft>>(
    kept?.drafts ?? new Map(Object.entries(typed).map(([id, text]) => [id, { text }])),
  );
  carriesTyped("addresses", () => drafts());
  let downloads: () => Iterable<Download> = () => [];
  let worded: () => string[] = () => [];
  const [area, setArea] = createSignal<Area | undefined>(undefined, { equals: sameArea });
  const [screen, setScreen] = createSignal(wholeWindow(), { equals: sameArea });
  const opening = new Map<string, Promise<void>>();
  /** What each page was first asked for, to ask again when that failed. */
  const asked = new Map(kept?.asked);
  /** How far down each page was when last asked, while it stays at that address. */
  /** What each page last sounded like for sure, once the owner changes it. */
  const sounds = new Map<string, PageSound>();
  const scrolls = new Map([...(kept?.scrolls ?? []), ...Object.entries(scroll)]);
  let placed: { id: string; at: Area } | undefined;
  /** The page that takes the keyboard once it shows, and what had the focus when it was picked. */
  let awaited: { id: string; from: Element | null } | undefined;
  /** The page the keyboard is in, or was until a menu or dialog borrowed it, and what had the focus before. */
  let typedIn: { id: string; from: Element | null } | undefined;

  const without = <T>(all: ReadonlyMap<string, T>, id: string) => new Map([...all].filter(([other]) => other !== id));
  const setDraft = (id: string, draft?: Draft) =>
    setDrafts((all) => (draft === undefined ? without(all, id) : new Map(all).set(id, draft)));
  const setLife = (id: string, life: Life) => setMade((all) => new Map(all).set(id, life));
  function setState(page: PageState) {
    batch(() => {
      setStates((all) => ({ ...all, [page.id]: page }));
      // What was sent stays in the box until the page has somewhere new to show.
      const sentFrom = drafts().get(page.id)?.sentFrom;
      if (sentFrom !== undefined && !(page.loading && page.url === sentFrom)) setDraft(page.id);
    });
  }
  function forget(id: string) {
    asked.delete(id);
    sounds.delete(id);
    batch(() => {
      setMade((all) => without(all, id));
      setDraft(id);
      setStates(({ [id]: _, ...rest }) => rest);
    });
  }

  const front = createMemo(() => {
    const tab = state.shownTab();
    return tab?.kind === "page" ? tab.id : undefined;
  });

  /** The page the owner has fill the window, until another tab is in front. */
  const [filling, setFilling] = createSignal<string>();
  /** A phone's or tablet's page keeps its size, and one in a full screen of its own fills the window already. */
  const canFill = () => {
    const id = front();
    const page = id === undefined ? undefined : states()[id];
    return page !== undefined && !page.gone && !page.full_screen && made().get(page.id) === "open" && area()?.screen !== true;
  };
  const isFull = createMemo(() => filling() !== undefined && filling() === front() && canFill());
  createEffect(on(front, () => setFilling(undefined), { defer: true }));

  /** The page in front that can be shown, and where it goes: its tab's area, or in full screen all of the window. */
  const target = createMemo(
    () => {
      const id = front();
      const page = id === undefined ? undefined : states()[id];
      if (page === undefined || page.gone || made().get(page.id) !== "open") return undefined;
      return { id: page.id, at: page.full_screen || isFull() ? screen() : area() };
    },
    undefined,
    { equals: (a, b) => a?.id === b?.id && sameArea(a?.at, b?.at) },
  );
  const cover = shell && createCover(shell, () => target()?.at);

  function open(shell: BrowserShell, id: string, address: string, typed: boolean): Promise<void> {
    asked.set(id, { address, typed });
    if (typed) scrolls.delete(id);
    const at = scrolls.get(id);
    batch(() => {
      setLife(id, "opening");
      setState(opened(id, address));
    });
    const load = () => (typed ? shell.go(id, address) : at === undefined ? shell.open(id, address) : shell.open(id, address, at));
    const sound = state.page(id)?.sound;
    // Before the page can make any.
    const asking = sound === undefined ? load() : within(startSound(shell, id, sound), SOUND_MS).then(load);
    const done = asking.then(
      () => {
        if (made().has(id)) setLife(id, "open");
        else quietly(shell.close(id));
      },
      (error: unknown) => {
        if (!made().has(id)) return;
        batch(() => {
          setLife(id, { problem: messageOf(error) });
          setState({ ...opened(id, address), loading: false });
        });
      },
    );
    opening.set(id, done);
    return done.finally(() => opening.delete(id));
  }

  function problem(id: string): string | undefined {
    const life = made().get(id);
    return typeof life === "object" ? life.problem : undefined;
  }

  const nameOf = (id: string) => {
    const page = state.page(id);
    return page?.title || page?.url || states()[id]?.url || "New page";
  };

  /** What was typed for the address and stands nowhere but in this window. */
  function unsent(id: string): string | undefined {
    const text = drafts().get(id)?.text.trim();
    if (text) return text === states()[id]?.url ? undefined : text;
    const first = asked.get(id);
    return made().get(id) !== "open" && first?.typed ? first.address : undefined;
  }

  /** What a new window would take something from, a download whose page is closed included. */
  function holding(): Holding[] {
    const why = new Map<string, NonNullable<PageState["holds"]>>();
    for (const [id, { holds }] of Object.entries(states())) if (holds !== undefined) why.set(id, holds);
    for (const id of worded()) if (state.hasPage(id)) why.set(id, "typed");
    return [
      ...[...why].map(([page, why]) => ({ page, title: nameOf(page), why })),
      ...[...downloads()]
        .filter((download) => unfinished(download) && !why.has(download.page))
        .map((download) => ({ title: fileName(download.path), why: "downloading" as const })),
    ];
  }

  /** Has the shell keep what the pages hold for the next window, and say how far down each is, for `scroll`. Gives those that did not answer. */
  async function settle(): Promise<Holding[]> {
    if (shell === undefined || made().size === 0) return [];
    const tabs = state.sessions().flatMap(({ id }) => state.pagesOf(id).map((page) => page.id));
    const { scroll, owing } = await shell.settle(tabs);
    for (const [id, at] of Object.entries(scroll)) scrolls.set(id, at);
    return owing.filter((id) => state.hasPage(id)).map((page) => ({ page, title: nameOf(page), why: "answers" }));
  }

  /** The files that end with the window. */
  async function unfinishedDownloads(): Promise<string[]> {
    const answered = shell && (await within(shell.downloads(), DOWNLOADS_MS));
    return (answered ?? [...downloads()]).filter(unfinished).map(({ path }) => fileName(path));
  }

  const areElsewhere = () => shell?.elsewhere?.are() === true;
  /**
   * Opens the pages in this window that an update left in the one before it. False when one has yet to hand over what it
   * holds or `may` answers no, asked before and after that, unless they are to come `anyway`.
   */
  async function comeHome(anyway = false, may: () => boolean = () => true): Promise<boolean> {
    if (!areElsewhere()) return true;
    if (!anyway && !may()) return false;
    const owing = await settle().catch((error: unknown) => {
      if (!anyway) throw error;
      return [];
    });
    if (!anyway && (owing.length > 0 || (await unfinishedDownloads()).length > 0 || !may())) return false;
    await shell!.elsewhere!.comeHome();
    return true;
  }

  /** Resolves true once the page can take a call, or false when it closed or never opened. */
  async function ready(id: string) {
    await opening.get(id);
    return made().get(id) === "open";
  }

  function giveKeyboard(shell: BrowserShell, id: string) {
    typedIn = { id, from: document.activeElement };
    // Otherwise it gets the keyboard when the menu or dialog that has it closes.
    if (!cover?.keyboard()) quietly(shell.focus(id));
  }

  function focusPage(shell: BrowserShell, id: string) {
    if (placed?.id === id) giveKeyboard(shell, id);
    else awaited = { id, from: document.activeElement };
  }

  /** Gives the keyboard to the page in front, if there is one. */
  function focusFront() {
    const id = front();
    if (shell !== undefined && id !== undefined) focusPage(shell, id);
  }

  /** Takes the keyboard from the page, for one of Feresa's own controls. */
  function takeKeyboard() {
    awaited = undefined;
    typedIn = undefined;
    if (placed !== undefined) quietly(shell!.focus(null));
  }

  /** One of Feresa's own controls got the focus. */
  function focused() {
    // From a menu or dialog that hands it back as it closes: the page may have had the keyboard before.
    if (!cover?.keyboard()) takeKeyboard();
  }

  async function go(id: string, typed: string) {
    setDraft(id, { text: typed, sentFrom: states()[id]?.url ?? "" });
    if (shell === undefined) return;
    if (!made().has(id) || problem(id) !== undefined) {
      focusPage(shell, id);
      return open(shell, id, typed, true);
    }
    if (!(await ready(id))) return;
    const gone = shell.go(id, typed);
    focusPage(shell, id);
    await gone;
  }

  async function act(id: string, action: PageAction) {
    if (shell === undefined) return;
    const failed = problem(id) === undefined ? undefined : asked.get(id);
    if (failed !== undefined) {
      if (action === "reload" || action === "hard_reload") await open(shell, id, failed.address, failed.typed);
      return;
    }
    if (await ready(id)) await shell.act(id, action);
  }

  const soundOf = (id: string) => state.page(id)?.sound ?? OWN_SOUND;

  /** A page that cannot be made quieter opens muted, as its tab then says: full sound would come unasked. */
  async function startSound(shell: BrowserShell, id: string, sound: PageSound) {
    try {
      await shell.sound(id, sound);
    } catch {
      const muted = { ...sound, muted: true };
      state.setPageSound(id, muted);
      quietly(shell.sound(id, muted));
    }
  }

  async function setSound(id: string, sound: PageSound) {
    if (!sounds.has(id)) sounds.set(id, soundOf(id));
    state.setPageSound(id, sound);
    // One that is not open yet takes it along when it opens.
    if (shell === undefined || !made().has(id) || !(await ready(id))) return;
    try {
      await shell.sound(id, soundOf(id));
      sounds.set(id, sound);
    } catch (error) {
      if (soundOf(id) === sound) state.setPageSound(id, sounds.get(id) ?? OWN_SOUND);
      throw error;
    }
  }

  if (shell !== undefined && cover !== undefined) {
    createEffect(() => {
      const id = front();
      const address = id === undefined ? undefined : state.page(id)?.url;
      if (id !== undefined && address && !made().has(id)) void open(shell, id, address, false);
    });

    createEffect(() => {
      const id = front();
      if (awaited?.id !== id) awaited = undefined;
      const page = target();
      untrack(() => cover.turnTo(page?.id));
      if (page === undefined || cover.hides()) {
        if (placed === undefined) return;
        placed = undefined;
        quietly(shell.place(null));
        // It may have had the keyboard, which would stay with a window nobody sees.
        quietly(shell.focus(null));
        return;
      }
      const { at } = page;
      if (at === undefined || (placed?.id === page.id && sameArea(placed.at, at))) return;
      placed = { id: page.id, at };
      const answered = cover.placing();
      void shell.place(page.id, at).then(answered, answered);
      if (awaited?.id !== page.id) return;
      awaited = undefined;
      giveKeyboard(shell, page.id);
    });

    createEffect(
      on(cover.keyboard, (borrowed, before) => {
        if (borrowed) quietly(shell.focus(null));
        else if (before && typedIn !== undefined && typedIn.id === front()) focusPage(shell, typedIn.id);
      }),
    );

    createEffect(() => {
      // No session is known before, and those an update left open are not to close.
      if (state.lists().state !== "ready") return;
      for (const id of new Set([...made().keys(), ...drafts().keys()])) {
        if (state.hasPage(id)) continue;
        const life = made().get(id);
        forget(id);
        if (life === "open") quietly(shell.close(id));
      }
    });

    onCleanup(
      shell.elsewhere?.onHome(() => {
        // Each opens again when its tab is shown, with what `settle` kept of it.
        batch(() => {
          asked.clear();
          setStates({});
          setMade(new Map());
        });
      }) ?? (() => {}),
    );

    /** The page now in front takes over a keyboard that was in a page, never one the owner is using in the interface. */
    const passKeyboard = () => {
      if (!document.hasFocus()) focusFront();
    };
    // The window coming back to the front gives its focus to the element that had it, which is nobody moving on.
    const onFocusIn = (event: FocusEvent) => {
      if (awaited !== undefined && event.target !== awaited.from) awaited = undefined;
      if (typedIn !== undefined && event.target !== typedIn.from && !borrowsKeyboard(event.target)) typedIn = undefined;
    };
    document.addEventListener("focusin", onFocusIn);
    onCleanup(() => document.removeEventListener("focusin", onFocusIn));
    onCleanup(
      shell.onPressed(() => {
        if (placed !== undefined) typedIn = { id: placed.id, from: document.activeElement };
      }),
    );
    const onResize = () => setScreen(wholeWindow());
    window.addEventListener("resize", onResize);
    onCleanup(() => window.removeEventListener("resize", onResize));
    onCleanup(
      shell.onState((page) => {
        if (!made().has(page.id)) return;
        if (page.url !== "" && page.url !== states()[page.id]?.url) scrolls.delete(page.id);
        batch(() => {
          setState(page);
          state.setPage(page.id, page.url === "" ? { title: page.title } : { url: page.url, title: page.title });
        });
      }),
    );
    onCleanup(
      shell.onOpened(({ id, opener, url, behind, native }) => {
        const from = state.page(opener);
        if (from === undefined) return quietly(shell.close(id));
        // The owner may be looking on, and stays with the page Claude opened it from.
        const isClaudes = states()[opener]?.holds === "claude";
        const inView = front() === opener && !isClaudes;
        batch(() => {
          setLife(id, "open");
          // One that keeps its opener may be a sign-in, and a new window would end it.
          setState({ ...opened(id, url), ...(native ? { holds: "popup" as const } : {}) });
          state.openPage(from.sessionId, url, { id, behind: behind || !inView, after: tabKey({ kind: "page", id: opener }) });
        });
        if (front() === id) passKeyboard();
      }),
    );
    onCleanup(
      shell.onClosed((id) => {
        const wasInFront = front() === id;
        batch(() => {
          forget(id);
          state.closeTab({ kind: "page", id });
        });
        if (wasInFront) passKeyboard();
      }),
    );
    onCleanup(
      shell.onSoundLost(() => {
        for (const id of made().keys()) {
          const sound = soundOf(id);
          if (!sound.muted && sound.volume < 100) void startSound(shell, id, sound);
        }
      }),
    );
  }

  return {
    /** The page as the shell last reported it; undefined until it is asked to load. */
    of: (id: string): PageState | undefined => states()[id],
    /** The page tab in front, a new page's included; undefined while a page of Feresa's own covers it. */
    front,
    /** A tab that has had no address yet. */
    isNew: (id: string) => states()[id] === undefined && !state.page(id)?.url,
    /** The shell has made it, and takes what is asked of it. */
    isOpen: (id: string) => made().get(id) === "open",
    /** Why the page could not be opened, until it is asked for again. */
    problem,
    /** What stands in the address box in place of the page's address. */
    typed: (id: string): string | undefined => drafts().get(id)?.text,
    setTyped: (id: string, text?: string) => setDraft(id, text === undefined ? undefined : { text }),
    /** The name its tab goes by. */
    nameOf,
    holding,
    /** Takes the downloads from the list the owner sees, so that Quit and an update name the same ones. */
    followDownloads(of: () => Iterable<Download>) {
      downloads = of;
    },
    /** Takes the pages where the owner has typed something for a chat that is not sent. */
    followWords(of: () => string[]) {
      worded = of;
    },
    settle,
    /** An update left them in the window before this one, where they go on. */
    areElsewhere,
    /** When that was. */
    elsewhereSince: () => shell?.elsewhere?.since ?? 0,
    /** Whether an update can leave them in this window. */
    mayStay: () => shell?.elsewhere?.mayStay() === true,
    comeHome,
    /** How far down each page is, as last heard, also from the window before this one. */
    scroll(): Record<string, number> | undefined {
      const all = [...scrolls].filter(([id]) => state.hasPage(id));
      return all.length === 0 ? undefined : Object.fromEntries(all);
    },
    /** What stands in the address boxes and was not sent, for the window after this one. */
    unsent(): Record<string, string> | undefined {
      const all = [...new Set([...drafts().keys(), ...asked.keys()])].flatMap((id) => {
        const text = state.hasPage(id) ? unsent(id) : undefined;
        return text === undefined ? [] : [[id, text] as const];
      });
      return all.length === 0 ? undefined : Object.fromEntries(all);
    },
    unfinishedDownloads,
    /** Where the page in front goes, as `PageTab` lays it out. */
    area,
    setArea,
    /** What stands in for the page in front while a dialog is over it, and where. */
    picture: () => {
      const src = cover?.still();
      const at = target()?.at;
      return src === undefined || at === undefined ? undefined : { src, at };
    },
    /** Loads what was typed, an address or words to search for, and hands the page the keyboard. */
    go,
    act,
    soundOf,
    /** Remembered for the tab, whatever page it shows. */
    setSound,
    /** Loads an address for Claude, in front or not, and leaves the keyboard where it is. */
    async load(id: string, address: string) {
      if (shell === undefined) return;
      if (!made().has(id) || problem(id) !== undefined) await open(shell, id, address, false);
      else if (await ready(id)) await shell.open(id, address);
    },
    /** Loads a remembered page that has not been shown yet. */
    async wake(id: string) {
      const address = state.page(id)?.url;
      if (shell !== undefined && address && !made().has(id)) await open(shell, id, address, false);
      else await ready(id);
    },
    /** The page in front is drawn in the interface's own document, under what lies over it. */
    isInDocument: () => shell?.inDocument === true,
    canFill,
    isFull,
    /** Has the page in front fill the window, or go back to its tab. */
    toggleFull() {
      if (!canFill()) return;
      setFilling(isFull() ? undefined : front());
      focusFront();
    },
    leaveFull: () => setFilling(undefined),
    focusFront,
    takeKeyboard,
    focused,
  };
}

export type Pages = ReturnType<typeof createPages>;
