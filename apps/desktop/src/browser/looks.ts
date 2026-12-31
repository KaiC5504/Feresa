import { batch, createEffect, createSignal, on, onCleanup, untrack } from "solid-js";
import type { Connection } from "../client/connection";
import type { LookedPage } from "../protocol/LookedPage";
import type { OwnerAsked } from "../protocol/OwnerAsked";
import type { PageAnswer } from "../protocol/PageAnswer";
import type { PageLook } from "../protocol/PageLook";
import { type AppState, messageOf } from "../state/app";
import type { ClaudePages } from "./claude";
import type { Pages } from "./pages";
import { isSame } from "./same";
import type { BrowserShell, LiveTold, LiveView } from "./shell";
import type { Tools } from "./tools";

const IS_CLAUDES = "Claude is using this page. Take it over first.";
/** A tap opens its page within this time. */
const OPENS_WITHIN = 2_000;

type Viewing = { look: number; view: LiveView };

/** The pages as the owner's phone sees and uses them, through the core. Call inside a reactive root. */
export function createLooks(shell: BrowserShell, conn: Connection, state: AppState, pages: Pages, claude: ClaudePages, tools: Tools) {
  /** The newest last. */
  const [looks, setLooks] = createSignal<PageLook[]>([]);
  /** The page a tap opened, by the look it was made in. */
  const [turned, setTurned] = createSignal<Record<number, string>>({});
  const [told, setTold] = createSignal<Record<string, LiveTold>>({});
  const [refused, setRefused] = createSignal<Record<string, string>>({});
  const viewing = new Map<string, Viewing>();
  const lastTold = new Map<number, string>();
  /** One thing at a time in each page. */
  const queues = new Map<string, Promise<unknown>>();
  /** The page that opened each, also once that one is closed. */
  const openers = new Map<string, string>();
  let tapped: { page: string; at: number } | undefined;

  function shownIn({ id, session_id: session, page }: PageLook): string | undefined {
    const open = state.pagesOf(session);
    const front = state.frontOf(session);
    const isOpen = (id: string | undefined) => id !== undefined && open.some((page) => page.id === id);
    /** A sign-in that is done closes its window, and the page it was for is to be seen again. */
    const orOpener = (id: string | undefined) => {
      while (id !== undefined && !isOpen(id)) id = openers.get(id);
      return id;
    };
    const wanted = [orOpener(turned()[id]), orOpener(page), front?.kind === "page" ? front.id : undefined, orOpener(claude.usedLast(session))];
    return wanted.find(isOpen);
  }

  function looked(id: string, isShown: boolean): LookedPage {
    const page = pages.of(id);
    const kept = state.page(id);
    const work = claude.workIn(id);
    const { field, pointer, ask } = (isShown ? told()[id] : undefined) ?? {};
    const trouble =
      pages.problem(id) ??
      refused()[id] ??
      (page?.gone ? "This page stopped working. Reload opens it again." : page?.failed ? "This page could not be loaded." : undefined);
    return {
      id,
      title: page?.title || kept?.title || "",
      url: page?.url ?? kept?.url ?? "",
      loading: page?.loading ?? false,
      can_back: page?.can_go_back ?? false,
      can_forward: page?.can_go_forward ?? false,
      taken: work?.taken ?? false,
      ...(work === undefined ? {} : { claude: work.what }),
      ...(field === undefined ? {} : { field }),
      ...(pointer === undefined || work === undefined || work.taken ? {} : { pointer }),
      ...(ask === undefined || work?.taken === false ? {} : { ask }),
      ...(trouble === undefined ? {} : { trouble }),
    };
  }

  createEffect(() => {
    for (const look of looks()) {
      const shown = shownIn(look);
      const all = state.pagesOf(look.session_id).map(({ id }) => looked(id, id === shown));
      const news = { id: look.id, pages: all, ...(shown === undefined ? {} : { shown }) };
      const text = JSON.stringify(news);
      if (lastTold.get(look.id) === text) continue;
      lastTold.set(look.id, text);
      conn.request("browser.looked", news).catch(() => {});
    }
  });

  createEffect(() => {
    const wanted = new Map<string, Viewing>();
    for (const look of looks()) {
      const shown = shownIn(look);
      if (shown === undefined) continue;
      if (!pages.isOpen(shown)) {
        if (pages.problem(shown) === undefined) untrack(() => void pages.wake(shown).catch(() => {}));
        continue;
      }
      const { width, height, scale } = look;
      wanted.set(shown, { look: look.id, view: { width, height, scale } });
    }
    untrack(() => turnTo(wanted));
  });

  function turnTo(wanted: Map<string, Viewing>) {
    for (const page of [...viewing.keys()]) if (!wanted.has(page)) end(page);
    for (const [page, one] of wanted) {
      const before = viewing.get(page);
      if (before !== undefined && isSame(before.view, one.view) && before.look === one.look) continue;
      // Another look has had no picture of it yet, though it looks the same.
      if (before !== undefined) void shell.live(page, null).catch(() => {});
      viewing.set(page, one);
      begin(page, one.view);
    }
  }

  function begin(page: string, view: LiveView) {
    tools.of(page).setAfar({ width: view.width, height: view.height, density: view.scale });
    shell.live(page, view).catch((error: unknown) => setRefused((all) => ({ ...all, [page]: messageOf(error) })));
  }

  function end(page: string) {
    viewing.delete(page);
    batch(() => {
      if (state.hasPage(page)) tools.of(page).setAfar();
      setTold(({ [page]: _, ...rest }) => rest);
      setRefused(({ [page]: _, ...rest }) => rest);
    });
    void shell.live(page, null).catch(() => {});
  }

  const forget = (id: number) => {
    lastTold.delete(id);
    setTurned(({ [id]: _, ...rest }) => rest);
  };
  onCleanup(
    conn.on("browser.look", (look) =>
      batch(() => {
        forget(look.id);
        setLooks((all) => [...all.filter(({ id }) => id !== look.id), look]);
      }),
    ),
  );
  onCleanup(
    conn.on("browser.look_over", ({ id }) =>
      batch(() => {
        forget(id);
        setLooks((all) => all.filter((look) => look.id !== id));
      }),
    ),
  );
  onCleanup(
    conn.on("browser.seen", ({ id, page }) => {
      if (viewing.get(page)?.look === id) void shell.liveSeen(page).catch(() => {});
    }),
  );
  createEffect(
    on(conn.state, (now) => {
      // The core tells of those that go on as soon as it is back.
      if (now === "open") return;
      lastTold.clear();
      setLooks([]);
    }),
  );

  onCleanup(
    shell.onLive(({ id: page, width, height, data }) => {
      const id = viewing.get(page)?.look;
      if (id !== undefined) conn.request("browser.picture", { id, page, width, height, data }).catch(() => {});
    }),
  );
  onCleanup(
    shell.onLiveTold((news) => {
      if (viewing.has(news.id)) setTold((all) => ({ ...all, [news.id]: news }));
    }),
  );
  onCleanup(
    shell.onLiveOver(() => {
      for (const [page, { view }] of viewing) begin(page, view);
    }),
  );
  onCleanup(
    shell.onOpened(({ id, opener, behind }) => {
      openers.set(id, opener);
      if (behind || tapped?.page !== opener || Date.now() - tapped.at > OPENS_WITHIN) return;
      for (const look of looks()) if (shownIn(look) === opener) setTurned((all) => ({ ...all, [look.id]: id }));
    }),
  );
  createEffect(() => {
    const front = pages.front();
    const session = front === undefined ? undefined : state.page(front)?.sessionId;
    if (session !== undefined) claude.useLast(session, front!);
  });

  const isClaudes = (page: string) => claude.workIn(page)?.taken === false;

  async function open(session: string, typed: string): Promise<string> {
    const address = await shell.webAddress(typed);
    const page = state.openPage(session, address, { behind: true });
    if (!state.hasPage(page)) throw new Error("This session can take no page now.");
    claude.useLast(session, page);
    void pages.load(page, address).catch(() => {});
    return page;
  }

  async function does({ page, session_id: session, deed }: OwnerAsked): Promise<string> {
    if (deed.deed === "open") return open(session, deed.url);
    if (page === undefined || !state.pagesOf(session).some(({ id }) => id === page)) throw new Error("This page is closed.");
    if (deed.deed === "take_over") {
      if (isClaudes(page)) claude.takeOverAfar(page);
      return "";
    }
    // Asked for while Claude had it, it stays refused, though it is taken over before its turn.
    if (isClaudes(page)) throw new Error(IS_CLAUDES);
    if (deed.deed === "answer") {
      // What it asks can be what the tap before is still waiting for.
      tapped = { page, at: Date.now() };
      await shell.touch(page, deed);
      return "";
    }
    const done = (queues.get(page) ?? Promise.resolve()).then(async () => {
      if (!state.hasPage(page)) throw new Error("This page is closed.");
      if (isClaudes(page)) throw new Error(IS_CLAUDES);
      claude.useLast(session, page);
      switch (deed.deed) {
        case "give_back":
          return claude.giveBack(page);
        case "go":
          // The page's own load can take as long as it likes.
          return void pages.load(page, await shell.webAddress(deed.url)).catch(() => {});
        case "back":
        case "forward":
        case "reload":
          return pages.act(page, deed.deed);
        case "close":
          return state.closeTab({ kind: "page", id: page });
        default:
          if (deed.deed === "tap") tapped = { page, at: Date.now() };
          return shell.touch(page, deed);
      }
    });
    queues.set(page, done.catch(() => {}));
    await done;
    return "";
  }

  onCleanup(
    conn.on("browser.owner_asked", (asked) => {
      void does(asked)
        .then(
          (text): PageAnswer => ({ text }),
          (error: unknown): PageAnswer => ({ text: messageOf(error), failed: true }),
        )
        .then((answer) => conn.request("browser.answer", { id: asked.id, answer }))
        // The core gave up on it, and has told the phone so.
        .catch(() => {});
    }),
  );
}
