import { createEffect, createSignal, on, onCleanup } from "solid-js";
import type { Connection } from "../client/connection";
import type { createNotice } from "../flows/Notice";
import { pick } from "../picker/request";
import { carry } from "../shell/carry";
import type { AppState } from "../state/app";
import { createDownloads } from "./downloads";
import { createFind } from "./find";
import type { Pages } from "./pages";
import { createPictures } from "./pictures";
import { createRecords } from "./records";
import { createSending } from "./sending";
import type { BrowserShell, Copied, PageAsk, SitePermission } from "./shell";
import { pageOf, siteOf } from "./site";
import { createTools } from "./tools";
import { keepVisits } from "./visits";

const CARD_KEY = "feresa.claude.card";

export type Popup = "menu" | "history" | "bookmarks" | "downloads" | "site" | "send" | "size";
/** `site` is the one of the page in front, when it has one. */
export type BrowserQuestion = { kind: "forget" } | { kind: "cookies"; site?: string } | { kind: "chrome"; folder: string };

/** Everything around the pages: what is kept of them, their questions, downloads and Find. Call inside a reactive root. */
export function createBrowsing(
  shell: BrowserShell,
  conn: Connection,
  state: AppState,
  pages: Pages,
  { attempt, tell }: Pick<ReturnType<typeof createNotice>, "attempt" | "tell">,
) {
  const records = createRecords(conn);
  const pictures = createPictures();
  const downloads = createDownloads(shell, records);
  pages.followDownloads(downloads.told);
  const find = createFind(shell, pages);
  const tools = createTools(shell, state, pages);
  const sending = createSending(shell, conn, state, pages, tools, { attempt, tell });
  keepVisits(shell, pages, records, pictures);

  const [popup, setPopup] = createSignal<Popup>();
  const [question, setQuestion] = createSignal<BrowserQuestion>();
  const [asks, setAsks] = createSignal<PageAsk[]>(carry("page questions", (): PageAsk[] => asks()) ?? []);
  /** Changes whenever something leaves the history, and whenever the shell has taken an answer. */
  const [forgotten, setForgotten] = createSignal({});
  const [answered, setAnswered] = createSignal({});
  const askGone = (id: number) => setAsks((all) => all.filter((ask) => ask.id !== id));
  onCleanup(shell.onAsk((ask) => setAsks((all) => [...all.filter(({ id }) => id !== ask.id), ask])));
  onCleanup(shell.onAskGone(askGone));
  onCleanup(shell.onNotice(tell));
  const [copied, setCopied] = createSignal<Copied | undefined>(carry("copied cookies", (): Copied | undefined => copied()));
  onCleanup(shell.onCopied(setCopied));
  createEffect(on(pages.front, () => setPopup(), { defer: true }));

  const [short, setShort] = createSignal(localStorage.getItem(CARD_KEY) === "short");
  function shorten(now: boolean) {
    setShort(now);
    try {
      localStorage.setItem(CARD_KEY, now ? "short" : "open");
    } catch {
      // A full or blocked storage only forgets it for the next start.
    }
  }

  /** Hands the keyboard back to the page, or to the address of one that is still new. */
  function giveBack() {
    const id = pages.front();
    if (id !== undefined && pages.of(id) !== undefined) pages.focusFront();
    else document.querySelector<HTMLElement>(".page-address")?.focus();
  }

  function closePopup() {
    setPopup();
    giveBack();
  }

  async function go(typed: string) {
    const id = pages.front();
    setPopup();
    if (id !== undefined) await attempt("The page could not be opened.", () => pages.go(id, typed));
  }

  return {
    records,
    pictures,
    downloads,
    find: {
      ...find,
      open() {
        setPopup();
        find.open();
      },
      close() {
        find.end();
        giveBack();
      },
    },
    attempt,
    tools,
    sending,
    /** The card of Claude at work, on every page, simulator and screen: shortened to its logo until the owner opens it. */
    claudeCard: {
      short,
      shorten() {
        shorten(true);
        giveBack();
      },
      open: () => shorten(false),
    },

    popup,
    /** Opens it with the keyboard in it. */
    open(which: Popup) {
      pages.takeKeyboard();
      setPopup(which);
    },
    /** A press elsewhere closes it, and leaves the keyboard where that press puts it. */
    dismiss: () => setPopup(),
    close: closePopup,
    giveBack,
    /** Loads an address in the page in front. */
    go,
    async openFile() {
      setPopup();
      const [path] = await pick("files");
      if (path === undefined) giveBack();
      else await go(path);
    },

    question,
    ask(asked: BrowserQuestion) {
      setPopup();
      setQuestion(asked);
    },
    endQuestion() {
      setQuestion();
      giveBack();
    },
    forgotten,
    async forgetPage(url: string) {
      await records.forgetPage(url);
      setForgotten({});
      await pictures.stills.forget((key) => key === pageOf(url));
    },
    async forgetAll() {
      await downloads.forgetEnded();
      await records.forgetAll();
      setForgotten({});
      const starred = new Set(records.bookmarks().map((bookmark) => siteOf(bookmark.url)));
      await Promise.all([pictures.stills.forget(() => true), pictures.icons.forget((site) => !starred.has(site))]);
    },
    clearCookies: (site: string | null) => shell.clearCookies(site),
    /** Shows how to bring them over: the copy itself starts in Chrome. */
    fromChrome() {
      setPopup();
      void attempt("Chrome's cookies cannot be copied.", async () => {
        const folder = await shell.fromChrome();
        setQuestion({ kind: "chrome", folder });
      });
    },
    /** What the last copy brought, until its card goes. */
    copied,
    hideCopied: () => setCopied(),

    /** The questions of one page, oldest first. */
    asksOf: (page: string) => asks().filter((ask) => ask.page === page),
    answered,
    answer(ask: PageAsk, allow: boolean) {
      askGone(ask.id);
      giveBack();
      void attempt("The answer did not reach the page.", async () => {
        await shell.answer(ask.id, allow);
        setAnswered({});
      });
    },
    permissions: (site: string) => shell.permissions(site),
    setPermission: (site: string, permission: SitePermission, allowed: boolean | null) =>
      shell.setPermission(site, permission, allowed),
    blocksAds: (site: string) => shell.blocksAds(site),
    async setBlocksAds(page: string, site: string, on: boolean) {
      await shell.setBlocksAds(site, on);
      await shell.act(page, "reload");
    },
  };
}

export type Browsing = ReturnType<typeof createBrowsing>;
