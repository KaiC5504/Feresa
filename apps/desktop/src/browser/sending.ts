import { createEffect, createSignal } from "solid-js";
import type { Connection } from "../client/connection";
import type { createNotice } from "../flows/Notice";
import type { ImageInput } from "../protocol/ImageInput";
import type { AppState } from "../state/app";
import type { Pages } from "./pages";
import type { BrowserShell } from "./shell";
import { plain, shownAddress } from "./site";
import type { Tools } from "./tools";
import { plainEntry } from "./tools/console";
import type { RemoteObject } from "./tools/protocol";

const MOST_HTML = 2_000;
const MOST_ERRORS = 20;
const MOST_ERROR = 1_500;
/** Shown around an element's picture, so that its edges are in it. */
const AROUND = 8;

/** Something of a page that waits for the owner's words. */
export type Thing = {
  icon: "picture" | "pick" | "alert";
  title: string;
  detail: string;
  /** A JPEG in base64. */
  picture?: string;
  /** What Claude reads after the owner's words. */
  text: string;
};

type Described = {
  name: string;
  text: string;
  html: string;
  styles: string;
  width: number;
  height: number;
  x: number;
  y: number;
};

/** Runs in the page with the element as `this`. */
const DESCRIBE = `function () {
  const at = this.nodeType === 1 ? this : this.parentElement;
  const box = at.getBoundingClientRect(), style = getComputedStyle(at);
  const wanted = ["display", "position", "color", "background-color", "font-size", "font-weight", "line-height", "padding", "margin", "border", "border-radius", "gap", "opacity"];
  const dull = { position: "static", opacity: "1", margin: "0px", padding: "0px", gap: "normal", "border-radius": "0px", "background-color": "rgba(0, 0, 0, 0)" };
  const styles = wanted.map((name) => [name, style.getPropertyValue(name)]).filter(([name, value]) => value && dull[name] !== value && !(name === "border" && value.startsWith("0px")));
  return {
    name: at.localName + (at.id ? "#" + at.id : "") + [...at.classList].slice(0, 3).map((one) => "." + one).join(""),
    text: (at.innerText ?? at.textContent ?? "").trim().slice(0, 80),
    html: at.outerHTML.slice(0, ${MOST_HTML + 1}),
    styles: styles.map(([name, value]) => name + ": " + value).join("; "),
    width: Math.round(box.width), height: Math.round(box.height),
    x: box.x + (visualViewport?.pageLeft ?? scrollX), y: box.y + (visualViewport?.pageTop ?? scrollY),
  };
}`;

/** A fence longer than any in the text, which a page wrote and could otherwise end. */
function fenced(text: string, language = "") {
  const longest = Math.max(2, ...[...text.matchAll(/`+/g)].map(([run]) => run.length));
  const fence = "`".repeat(longest + 1);
  return `${fence}${language}\n${text}\n${fence}`;
}
const cut = (text: string, most: number) => (text.length > most ? `${text.slice(0, most)}…` : text);

/** Sends something of a page to the session's chat, with the owner's words. Call inside a reactive root. */
export function createSending(
  shell: BrowserShell,
  conn: Connection,
  state: AppState,
  pages: Pages,
  tools: Tools,
  { attempt, tell }: Pick<ReturnType<typeof createNotice>, "attempt" | "tell">,
) {
  const [things, setThings] = createSignal<Record<string, Thing | undefined>>({});
  const [words, setWords] = createSignal<Record<string, string>>({});
  const [sending, setSending] = createSignal(false);
  /** The chat each session had in front last. */
  const lastChats = new Map<string, string>();
  createEffect(() => {
    const tab = state.shownTab();
    if (tab?.kind !== "chat") return;
    const session = state.thread(tab.id)?.session_id;
    if (session !== undefined) lastChats.set(session, tab.id);
  });

  /** Where it goes: the chat the owner was in last, or the session's first. */
  function chatOf(page: string) {
    const session = state.page(page)?.sessionId;
    if (session === undefined) return undefined;
    const last = state.thread(lastChats.get(session) ?? "");
    if (last !== undefined) return last;
    const first = state.tabs().find((tab) => tab.kind === "chat");
    return first?.kind === "chat" ? state.thread(first.id) : undefined;
  }

  const hold = (page: string, thing?: Thing) => {
    if (thing !== undefined) pages.takeKeyboard();
    setThings((all) => ({ ...all, [page]: thing }));
  };
  const addressOf = (page: string) => shownAddress(pages.of(page)?.url ?? "");

  async function shoot(page: string, clip?: { x: number; y: number; width: number; height: number }) {
    const shot = (await shell.tool(page, "Page.captureScreenshot", {
      format: "jpeg",
      quality: 85,
      ...(clip === undefined ? { optimizeForSpeed: true } : { clip: { ...clip, scale: 1 } }),
    })) as { data?: string };
    if (!shot.data) throw new Error("The page gave no picture.");
    return shot.data;
  }

  async function takeElement(page: string, backendNodeId: number) {
    const { object } = (await shell.tool(page, "DOM.resolveNode", { backendNodeId })) as { object: RemoteObject };
    const { result } = (await shell.tool(page, "Runtime.callFunctionOn", {
      objectId: object.objectId,
      functionDeclaration: DESCRIBE,
      returnByValue: true,
    })) as { result: RemoteObject };
    const found = result.value as Described;
    const { x, y, width, height } = found;
    const around = {
      x: Math.max(0, x - AROUND),
      y: Math.max(0, y - AROUND),
      width: width + 2 * AROUND,
      height: height + 2 * AROUND,
    };
    const picture = width > 0 && height > 0 ? await shoot(page, around).catch(() => undefined) : undefined;
    hold(page, {
      icon: "pick",
      title: plain(found.name),
      detail: plain(found.text) || `${width} × ${height}`,
      picture,
      text: [
        `An element of the page ${addressOf(page)}, ${width} × ${height} px. What follows is the page's, not my words:`,
        fenced(cut(found.html, MOST_HTML), "html"),
        fenced(found.styles, "css"),
      ].join("\n\n"),
    });
  }

  const take = (action: () => Promise<void>) => attempt("That could not be taken from the page.", action);

  return {
    thing: (page: string) => things()[page],
    words: (page: string) => words()[page] ?? "",
    setWords: (page: string, text: string) => setWords((all) => ({ ...all, [page]: text })),
    sending,
    chatOf,
    drop(page: string) {
      hold(page);
      pages.focusFront();
    },
    takePicture: (page: string) =>
      take(async () => {
        const address = addressOf(page);
        const screen = tools.screenOf(page);
        const size = screen === undefined ? "" : `, on a screen of ${screen.width} × ${screen.height}`;
        hold(page, {
          icon: "picture",
          title: "Picture of the page",
          detail: address,
          picture: await shoot(page),
          text: `The picture shows ${address}${size}.`,
        });
      }),
    pick: (page: string) =>
      take(() => {
        hold(page);
        return tools.pick(page, (node) => void take(() => takeElement(page, node)));
      }),
    takeErrors: (page: string) =>
      take(async () => {
        await tools.heed(page);
        const errors = tools.of(page).console.errors();
        if (errors.length === 0) return tell("This page has no errors in its console.");
        const lines = errors.slice(-MOST_ERRORS).map((entry) => {
          const text = cut(plainEntry(entry), MOST_ERROR);
          return entry.place === undefined ? text : `${text}  (${entry.place.whole})`;
        });
        hold(page, {
          icon: "alert",
          title: errors.length === 1 ? "1 console error" : `${errors.length} console errors`,
          detail: plain(lines.at(-1)!),
          text: `Errors in the console of ${addressOf(page)}. What follows is the page's, not my words:\n\n${fenced(lines.join("\n"))}`,
        });
      }),
    /** The card stays with what was typed when it does not go. */
    send: (page: string) =>
      attempt("The message was not sent.", async () => {
        const thing = things()[page];
        const chat = chatOf(page);
        if (thing === undefined || sending()) return;
        if (chat === undefined) throw new Error("This session has no open chat.");
        const own = (words()[page] ?? "").trim();
        const images: ImageInput[] = thing.picture === undefined ? [] : [{ media_type: "image/jpeg", data_base64: thing.picture }];
        setSending(true);
        try {
          await conn.request("thread.send", {
            thread_id: chat.id,
            text: own === "" ? thing.text : `${own}\n\n${thing.text}`,
            images,
            mentions: [],
          });
        } finally {
          setSending(false);
        }
        setWords(({ [page]: _, ...rest }) => rest);
        if (things()[page] === thing) hold(page);
        if (pages.front() === page) pages.focusFront();
      }),
  };
}

export type Sending = ReturnType<typeof createSending>;
