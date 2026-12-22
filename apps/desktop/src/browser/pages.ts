import { batch, createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import type { AppState } from "../state/app";
import { tabKey } from "../state/tabs";
import type { BrowserShell, PageAction, PageKey, PageState, Rect } from "./shell";

/** What a key asks of the page in front; the rest are Feresa's own shortcuts. */
export function pageKey({ code, ctrl, shift, alt }: Omit<PageKey, "page">): PageAction | "address" | undefined {
  if (alt) {
    if (ctrl || shift) return undefined;
    return code === "ArrowLeft" ? "back" : code === "ArrowRight" ? "forward" : undefined;
  }
  if (code === "F5") return ctrl || shift ? "hard_reload" : "reload";
  if (code === "KeyR" && ctrl) return shift ? "hard_reload" : "reload";
  if (code === "KeyL" && ctrl && !shift) return "address";
  if (code === "F12" && !ctrl && !shift) return "devtools";
  return undefined;
}

const sameRect = (a: Rect | undefined, b: Rect | undefined) =>
  a === b ||
  (a !== undefined && b !== undefined && a.x === b.x && a.y === b.y && a.width === b.width && a.height === b.height);

const wholeWindow = (): Rect => ({ x: 0, y: 0, width: window.innerWidth, height: window.innerHeight });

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

/** A page that closed meanwhile refuses these calls, which leaves nothing to say to the owner. */
const quietly = (call: Promise<void>) => void call.catch(() => {});

/**
 * Keeps the shell's pages in step with the tabs: one is opened when its tab is first shown, shown
 * while it is in front, and closed with its tab. Call inside a reactive root.
 */
export function createPages(shell: BrowserShell | undefined, state: AppState) {
  const [states, setStates] = createSignal<Record<string, PageState>>({});
  /** The pages the shell was asked for. */
  const [made, setMade] = createSignal<ReadonlyMap<string, "opening" | "open" | "failed">>(new Map());
  const [area, setArea] = createSignal<Rect | undefined>(undefined, { equals: sameRect });
  const [screen, setScreen] = createSignal(wholeWindow(), { equals: sameRect });
  const opening = new Map<string, Promise<void>>();
  /** What each page was first asked for, to ask again when that failed. */
  const asked = new Map<string, { address: string; typed: boolean }>();
  let placed: { id: string; at: Rect } | undefined;
  /** The page that takes the keyboard once it shows. */
  let awaited: string | undefined;

  const setState = (page: PageState) => setStates((all) => ({ ...all, [page.id]: page }));
  const setLife = (id: string, life: "opening" | "open" | "failed") => setMade((all) => new Map(all).set(id, life));
  function forget(id: string) {
    asked.delete(id);
    batch(() => {
      setMade((all) => new Map([...all].filter(([other]) => other !== id)));
      setStates(({ [id]: _, ...rest }) => rest);
    });
  }

  /** Its tab is still there, in a session that is not archived. */
  function hasTab(id: string) {
    const sessionId = state.page(id)?.sessionId;
    return state.sessions().some((s) => s.id === sessionId && !s.archived);
  }

  const front = createMemo<string | undefined>((before) => {
    if (state.covered()) return undefined;
    const tab = state.frontTab();
    if (tab !== undefined) return tab.kind === "page" ? tab.id : undefined;
    // The tab in view stays while another session's chats load, as in the window itself.
    const loading = state.selectedSession() !== undefined && (state.tabsLoading()?.state ?? "loading") === "loading";
    return loading && before !== undefined && hasTab(before) ? before : undefined;
  });

  function open(shell: BrowserShell, id: string, address: string, typed: boolean): Promise<void> {
    asked.set(id, { address, typed });
    batch(() => {
      setLife(id, "opening");
      setState(opened(id, address));
    });
    const done = (typed ? shell.go(id, address) : shell.open(id, address)).then(
      () => {
        if (made().has(id)) setLife(id, "open");
        else quietly(shell.close(id));
      },
      () => {
        if (!made().has(id)) return;
        batch(() => {
          setLife(id, "failed");
          setState({ ...opened(id, address), loading: false, gone: true });
        });
      },
    );
    opening.set(id, done);
    return done.finally(() => opening.delete(id));
  }

  /** Resolves true once the page can take a call, or false when it closed or never opened. */
  async function ready(id: string) {
    await opening.get(id);
    return made().get(id) === "open";
  }

  function focusPage(shell: BrowserShell, id: string) {
    if (placed?.id === id) quietly(shell.focus(id));
    else awaited = id;
  }

  /** Gives the keyboard to the page in front, if there is one. */
  function focusFront() {
    const id = front();
    if (shell !== undefined && id !== undefined) focusPage(shell, id);
  }

  /** Takes the keyboard from the page, for one of Feresa's own controls. */
  function takeKeyboard() {
    awaited = undefined;
    if (placed !== undefined) quietly(shell!.focus(null));
  }

  async function go(id: string, typed: string) {
    if (shell === undefined) return;
    if (!made().has(id) || made().get(id) === "failed") {
      awaited = id;
      return open(shell, id, typed, true);
    }
    if (!(await ready(id))) return;
    const gone = shell.go(id, typed);
    focusPage(shell, id);
    await gone;
  }

  async function act(id: string, action: PageAction) {
    if (shell === undefined) return;
    const failed = made().get(id) === "failed" ? asked.get(id) : undefined;
    if (failed !== undefined) {
      if (action === "reload" || action === "hard_reload") await open(shell, id, failed.address, failed.typed);
      return;
    }
    if (await ready(id)) await shell.act(id, action);
  }

  if (shell !== undefined) {
    createEffect(() => {
      const id = front();
      const address = id === undefined ? undefined : state.page(id)?.url;
      if (id !== undefined && address && !made().has(id)) void open(shell, id, address, false);
    });

    createEffect(() => {
      const id = front();
      if (awaited !== id) awaited = undefined;
      const page = id === undefined ? undefined : states()[id];
      if (page === undefined || page.gone || made().get(page.id) !== "open") {
        if (placed === undefined) return;
        placed = undefined;
        quietly(shell.place(null));
        // It may have had the keyboard, which would stay with a window nobody sees.
        quietly(shell.focus(null));
        return;
      }
      const at = page.full_screen ? screen() : area();
      if (at === undefined || (placed?.id === page.id && sameRect(placed.at, at))) return;
      placed = { id: page.id, at };
      quietly(shell.place(page.id, at));
      if (awaited !== page.id) return;
      awaited = undefined;
      quietly(shell.focus(page.id));
    });

    createEffect(() => {
      for (const [id, life] of made()) {
        if (hasTab(id)) continue;
        forget(id);
        if (life === "open") quietly(shell.close(id));
      }
    });

    /** The page now in front takes over a keyboard that was in a page, never one the owner is using in the interface. */
    const passKeyboard = () => {
      if (!document.hasFocus()) focusFront();
    };
    const onResize = () => setScreen(wholeWindow());
    window.addEventListener("resize", onResize);
    onCleanup(() => window.removeEventListener("resize", onResize));
    onCleanup(
      shell.onState((page) => {
        if (!made().has(page.id)) return;
        batch(() => {
          setState(page);
          state.setPage(page.id, page.url === "" ? { title: page.title } : { url: page.url, title: page.title });
        });
      }),
    );
    onCleanup(
      shell.onOpened(({ id, opener, url, behind }) => {
        const from = state.page(opener);
        if (from === undefined) return quietly(shell.close(id));
        batch(() => {
          setLife(id, "open");
          setState(opened(id, url));
          state.openPage(from.sessionId, url, { id, behind, after: tabKey({ kind: "page", id: opener }) });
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
  }

  return {
    /** The page as the shell last reported it; undefined until it is asked to load. */
    of: (id: string): PageState | undefined => states()[id],
    /** The page tab in front, a new page's included; undefined while the start page or the GitHub page covers it. */
    front,
    /** The pages an update would take something from. */
    holding: () =>
      Object.values(states()).flatMap((page) =>
        page.holds === undefined ? [] : [{ title: page.title || page.url, why: page.holds }],
      ),
    /** Where the page in front goes, as `PageTab` lays it out. */
    area,
    setArea,
    /** Loads what was typed, an address or words to search for, and hands the page the keyboard. */
    go,
    act,
    focusFront,
    takeKeyboard,
  };
}

export type Pages = ReturnType<typeof createPages>;
