import { createEffect, createMemo, createSignal, on, onCleanup } from "solid-js";
import type { Connection } from "../client/connection";
import type { Attempt } from "../flows/Notice";
import type { BrowserAsked } from "../protocol/BrowserAsked";
import type { ImageInput } from "../protocol/ImageInput";
import type { PageAnswer } from "../protocol/PageAnswer";
import type { PageTask } from "../protocol/PageTask";
import { carry } from "../shell/carry";
import type { AppState } from "../state/app";
import { tabKey } from "../state/tabs";
import type { Pages } from "./pages";
import type { BrowserShell, PagePicture } from "./shell";
import { plain, shownTitle } from "./site";
import { type Ask, createWorks } from "./works";

const WORDS = {
  taken: "The owner took this page over.",
  late: "The page took too long.",
  again: "What you asked for may have been done: read the page before you do it again.",
  yours: "You have this page",
  back: "Has the page back",
};

/** How Claude names a page, as the shell does. */
const nameOf = (id: string) => id.slice(-4);

function doing(task: PageTask): string {
  switch (task.tool) {
    case "open":
      return `Opening ${shownTitle({ url: task.url, title: "" })}`;
    case "read":
      return "Reading the page";
    case "screenshot":
      return "Looking at the page";
    case "script":
      return "Running a script";
    case "log":
      return "Reading the log";
  }
  switch (task.action) {
    case "click":
      return "Clicking";
    case "hover":
      return "Pointing";
    case "type":
      return "Typing";
    case "press":
      return `Pressing ${task.text ?? "a key"}`;
    case "select":
      return `Choosing ${task.text ?? "an option"}`;
    case "scroll":
      return "Scrolling";
    case "wait":
      return `Waiting for “${task.text ?? ""}”`;
    case "back":
      return "Going back";
    case "forward":
      return "Going forward";
    case "reload":
      return "Reloading";
    case "close":
      return "Closing the page";
  }
}

/** In the size its places are given in: the screen's own pixels can be more. */
async function fitted({ data, width, height }: PagePicture): Promise<ImageInput> {
  const own = { media_type: "image/jpeg", data_base64: data };
  if (typeof OffscreenCanvas === "undefined") return own;
  const bytes = Uint8Array.from(atob(data), (letter) => letter.charCodeAt(0));
  const image = await createImageBitmap(new Blob([bytes], { type: "image/jpeg" }));
  if (image.width === width && image.height === height) return own;
  const canvas = new OffscreenCanvas(width, height);
  const paint = canvas.getContext("2d")!;
  paint.imageSmoothingQuality = "high";
  paint.drawImage(image, 0, 0, width, height);
  image.close();
  const small = await canvas.convertToBlob({ type: "image/jpeg", quality: 0.8 });
  const url = await new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(reader.result as string);
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(small);
  });
  return { media_type: "image/jpeg", data_base64: url.slice(url.indexOf(",") + 1) };
}

/** Does in the pages what the chats' Claude asks for through the core. Call inside a reactive root. */
export function createClaudePages(shell: BrowserShell, conn: Connection, state: AppState, pages: Pages, attempt: Attempt) {
  const rest = (page: string) => void shell.rest(page).catch(() => {});
  const works = createWorks("pages", conn, attempt, WORDS, rest);
  const { change, goOn, inTurn } = works;
  const [picture, setPicture] = createSignal<{ page: string; src: string }>();
  const lastUsed = new Map<string, string>(carry("pages used last", (): [string, string][] => [...lastUsed]));

  function find(task: PageTask, thread: string, session: string): string {
    const open = state.pagesOf(session).filter(({ url }) => url !== "");
    const list = open.map(({ id, url }) => `${nameOf(id)} ${url}`).join("\n");
    const listed = list === "" ? "No page is open; open one with browser_open." : `Open pages:\n${list}`;
    if (task.page !== undefined) {
      const found = open.find(({ id }) => id.toLowerCase().endsWith(task.page!.trim().toLowerCase()) && task.page!.trim() !== "");
      if (found === undefined) throw new Error(`There is no page ${task.page}. ${listed}`);
      return found.id;
    }
    const last = lastUsed.get(thread);
    if (last === undefined || !open.some(({ id }) => id === last)) throw new Error(`Say which page. ${listed}`);
    return last;
  }

  async function run({ thread_id: thread, session_id: session, task }: BrowserAsked, ask: Ask): Promise<PageAnswer> {
    let page: string;
    let address: string | undefined;
    if (task.tool === "open") {
      const workdir = state.sessions().find(({ id }) => id === session)?.workdir ?? "";
      address = await shell.address(workdir, task.url);
      if (ask.refused !== undefined) throw new Error(ask.refused);
      page =
        task.page === undefined
          ? state.openPage(session, address, { behind: true, after: tabKey({ kind: "chat", id: thread }) })
          : find(task, thread, session);
      if (!state.hasPage(page)) throw new Error("This session can take no page now.");
    } else page = find(task, thread, session);

    ask.place = page;
    goOn(ask);
    return inTurn(page, ask, async () => {
      lastUsed.set(thread, page);
      works.use(page, thread, session, doing(task));
      if (address === undefined) await pages.wake(page);
      else await pages.load(page, address);
      goOn(ask);
      const problem = pages.problem(page);
      if (problem !== undefined) throw new Error(problem);
      ask.begun = true;
      const used = await shell.use(page, task);
      goOn(ask);
      if (task.tool === "act") change(page, { what: plain(used.text.split("\n", 1)[0]!).replace(/\.$/, "") });
      return { text: used.text, ...(used.picture === undefined ? {} : { image: await fitted(used.picture) }) };
    });
  }

  onCleanup(conn.on("browser.asked", (asked) => works.reply(asked, (ask) => run(asked, ask))));
  // Not before the sessions are there, or it would find none of their pages.
  const isReady = createMemo(() => state.lists().state === "ready");
  createEffect(() => {
    if (conn.state() !== "open" || !isReady()) return;
    conn.request("browser.serve", {}).catch((error: unknown) => console.warn("the browser is not Claude's to use", error));
  });
  createEffect(() => {
    if (isReady()) works.drop(({ place }) => !state.hasPage(place));
  });

  const [previews, setPreviews] = createSignal(0);
  const [inView, setInView] = createSignal(!document.hidden);
  const onVisibility = () => setInView(!document.hidden);
  document.addEventListener("visibilitychange", onVisibility);
  onCleanup(() => document.removeEventListener("visibilitychange", onVisibility));
  /** The page the preview shows: the one Claude used last in the session in view. */
  const previewed = createMemo(() => {
    const session = state.selectedSession()?.id;
    return works.works().findLast((work) => work.session === session && !work.over);
  });
  const pictured = createMemo(() => (previews() > 0 && inView() ? previewed()?.place : undefined));
  createEffect(
    on(
      pictured,
      (page) => {
        if (page === undefined || page !== picture()?.page) setPicture();
        void shell.picture(page ?? null).catch(() => {});
      },
      { defer: true },
    ),
  );
  onCleanup(
    shell.onPicture(({ id, data }) => {
      if (id === pictured()) setPicture({ page: id, src: `data:image/jpeg;base64,${data}` });
    }),
  );

  return {
    busy: works.busy,
    workIn: works.workIn,
    previewed,
    picture: () => picture()?.src,
    /** Pictures come while a preview is on the screen. Call as it is made. */
    watch() {
      setPreviews((count) => count + 1);
      onCleanup(() => setPreviews((count) => count - 1));
    },
    takeOver(page: string) {
      works.takeOver(page);
      pages.focusFront();
    },
    giveBack: works.giveBack,
    stop: works.stop,
  };
}

export type ClaudePages = ReturnType<typeof createClaudePages>;
