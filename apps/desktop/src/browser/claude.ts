import { createEffect, createMemo, createSignal, on, onCleanup } from "solid-js";
import type { Connection } from "../client/connection";
import type { Attempt } from "../flows/Notice";
import type { BrowserAsked } from "../protocol/BrowserAsked";
import type { ImageInput } from "../protocol/ImageInput";
import type { PageAnswer } from "../protocol/PageAnswer";
import type { PageTask } from "../protocol/PageTask";
import type { Thread } from "../protocol/Thread";
import { type AppState, messageOf } from "../state/app";
import { tabKey } from "../state/tabs";
import type { Pages } from "./pages";
import type { BrowserShell, PagePicture } from "./shell";
import { plain, shownTitle } from "./site";

/** A page a chat's Claude uses, from its first use until its turn ends. */
export type ClaudeWork = {
  page: string;
  thread: string;
  session: string;
  /** What it does, or did last. */
  what: string;
  /** The owner has it for now. */
  taken: boolean;
};

const TAKEN = "The owner took this page over, so nothing was done on it. Go on with something else, or end your turn and say what you wait for.";
const STOPPED = "The owner stopped this.";

/** How Claude names a page, as the shell does. */
const nameOf = (id: string) => id.slice(-4);

const isWorking = ({ status, background_agents }: Thread) =>
  (status !== "idle" && status !== "failed") || (background_agents ?? 0) > 0;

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
  /** The one used last comes last. */
  const [works, setWorks] = createSignal<ClaudeWork[]>([]);
  const [picture, setPicture] = createSignal<{ page: string; src: string }>();
  const lastUsed = new Map<string, string>();
  /** One thing at a time in each page. */
  const queues = new Map<string, Promise<unknown>>();
  /** Answers what is under way in a page with a refusal. */
  const refusals = new Map<string, (why: string) => void>();

  const workIn = (page: string) => works().find((work) => work.page === page);
  const change = (page: string, to: Partial<ClaudeWork>) =>
    setWorks((all) => all.map((work) => (work.page === page ? { ...work, ...to } : work)));

  function rest(done: (work: ClaudeWork) => boolean) {
    for (const { page } of works().filter(done)) void shell.rest(page).catch(() => {});
    setWorks((all) => all.filter((work) => !done(work)));
  }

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

  function use(page: string, thread: string, session: string, task: PageTask) {
    lastUsed.set(thread, page);
    const work = { page, thread, session, what: doing(task), taken: false };
    setWorks((all) => [...all.filter((other) => other.page !== page), work]);
  }

  /** `act` on the page once what came before is done, unless the owner takes the page meanwhile. */
  function inTurn(page: string, act: () => Promise<PageAnswer>): Promise<PageAnswer> {
    const before = queues.get(page) ?? Promise.resolve();
    const done = before.then(() => {
      if (workIn(page)?.taken) throw new Error(TAKEN);
      const refused = new Promise<never>((_, reject) => refusals.set(page, (why) => reject(new Error(why))));
      return Promise.race([act(), refused]).finally(() => refusals.delete(page));
    });
    queues.set(page, done.catch(() => {}));
    return done;
  }

  async function run({ thread_id: thread, session_id: session, task }: BrowserAsked): Promise<PageAnswer> {
    let page: string;
    let address: string | undefined;
    if (task.tool === "open") {
      const workdir = state.sessions().find(({ id }) => id === session)?.workdir ?? "";
      address = await shell.address(workdir, task.url);
      page =
        task.page === undefined
          ? state.openPage(session, address, { behind: true, after: tabKey({ kind: "chat", id: thread }) })
          : find(task, thread, session);
      if (!state.hasPage(page)) throw new Error("This session can take no page now.");
    } else page = find(task, thread, session);

    if (workIn(page)?.taken) throw new Error(TAKEN);
    return inTurn(page, async () => {
      use(page, thread, session, task);
      if (address === undefined) await pages.wake(page);
      else await pages.load(page, address);
      const problem = pages.problem(page);
      if (problem !== undefined) throw new Error(problem);
      const used = await shell.use(page, task);
      if (task.tool === "act") change(page, { what: plain(used.text.split("\n", 1)[0]!).replace(/\.$/, "") });
      return { text: used.text, ...(used.picture === undefined ? {} : { image: await fitted(used.picture) }) };
    });
  }

  onCleanup(
    conn.on("browser.asked", (asked) => {
      void run(asked)
        .catch((error: unknown): PageAnswer => ({ text: messageOf(error), failed: true }))
        .then((answer) => conn.request("browser.answer", { id: asked.id, answer }))
        // The core gave up on it, and has told Claude so.
        .catch(() => {});
    }),
  );
  createEffect(
    on(conn.state, (now) => {
      if (now === "open") conn.request("browser.serve", {}).catch((error: unknown) => console.warn("the browser is not Claude's to use", error));
      // Whose turns ended meanwhile is not known.
      else rest(() => true);
    }),
  );
  onCleanup(
    conn.on("thread.changed", (thread) => {
      if (!isWorking(thread)) rest((work) => work.thread === thread.id);
    }),
  );
  createEffect(() => {
    if (works().some(({ page }) => !state.hasPage(page))) setWorks((all) => all.filter(({ page }) => state.hasPage(page)));
  });

  const [previews, setPreviews] = createSignal(0);
  const [inView, setInView] = createSignal(!document.hidden);
  const onVisibility = () => setInView(!document.hidden);
  document.addEventListener("visibilitychange", onVisibility);
  onCleanup(() => document.removeEventListener("visibilitychange", onVisibility));
  /** The page the preview shows: the one Claude used last in the session in view. */
  const previewed = createMemo(() => {
    const session = state.selectedSession()?.id;
    return works().findLast((work) => work.session === session);
  });
  const pictured = createMemo(() => (previews() > 0 && inView() ? previewed()?.page : undefined));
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
    workIn,
    previewed,
    picture: () => picture()?.src,
    /** Pictures come while a preview is on the screen. Call as it is made. */
    watch() {
      setPreviews((count) => count + 1);
      onCleanup(() => setPreviews((count) => count - 1));
    },
    takeOver(page: string) {
      change(page, { taken: true, what: "You have this page" });
      refusals.get(page)?.(TAKEN);
      void shell.rest(page).catch(() => {});
      pages.focusFront();
    },
    giveBack: (page: string) => change(page, { taken: false, what: "Has the page back" }),
    /** The chat's own Stop. */
    stop({ thread }: ClaudeWork) {
      for (const work of works()) if (work.thread === thread) refusals.get(work.page)?.(STOPPED);
      void attempt("The chat did not stop.", async () => {
        await conn.request("thread.stop", { thread_id: thread });
      });
    },
  };
}

export type ClaudePages = ReturnType<typeof createClaudePages>;
