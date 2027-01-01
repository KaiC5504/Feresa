import { BlockList } from "node:net";
import { app, type Certificate } from "electron";
import type { BoxFrom, KeptPages } from "../kept";
import type { Pages } from "../pages";
import type { Commands, Shell } from "../shell";
import type { OpenPage } from "./page";
import { isOfFiles } from "./pickers";
import { isOfStores } from "./stores";
import { isOfPrinting } from "./watch";
import type { BoxAnswer, PageBox } from "../../src/shell/pageBox";

const REASONS: Record<number, string> = {
  [-6]: "The file is not there any more.",
  [-7]: "The site took too long to answer.",
  [-20]: "Feresa did not open this file. It is missing, or it is a shortcut or a link that can lead to another computer.",
  [-100]: "The site closed the connection.",
  [-101]: "The connection was cut.",
  [-102]: "The site refused the connection.",
  [-105]: "No site has this address.",
  [-106]: "This computer is not connected to the internet.",
  [-109]: "The site cannot be reached.",
  [-118]: "The site took too long to answer.",
  [-310]: "The site sends its pages round in a circle.",
  [-324]: "The site sent nothing.",
};
/** Chromium's numbers for what is wrong with a certificate. */
const isCertificates = (code: number) => code <= -200 && code > -300;

const HOME = new BlockList();
for (const [net, bits] of [["10.0.0.0", 8], ["127.0.0.0", 8], ["169.254.0.0", 16], ["172.16.0.0", 12], ["192.168.0.0", 16]] as const) HOME.addSubnet(net, bits);
for (const [net, bits] of [["::1", 128], ["fc00::", 7], ["fe80::", 10]] as const) HOME.addSubnet(net, bits, "ipv6");

/** This computer or one at home. No other name can have a rule of its own that forbids a bad certificate, which Electron does not tell. */
function isAtHome(host: string): boolean {
  if (host.startsWith("[")) return HOME.check(host.slice(1, -1), "ipv6");
  if (/^[\d.]+$/.test(host)) return HOME.check(host);
  return !host.includes(".") || /\.(localhost|local|internal|home\.arpa)$/.test(host);
}

type Open = { page: OpenPage; box: PageBox; from: BoxFrom };

/** What a page or its loading has to say, which the interface draws over the page: Electron would open a window of its own, or say nothing. */
export class Boxes {
  private last: number;
  private open: Open[] = [];
  /** The boxes of this page are others now. */
  changed: (page: OpenPage) => void = () => {};
  /** The sites whose certificate the owner took as it is, until Feresa ends. */
  private readonly trusted: Set<string>;

  constructor(
    private readonly shell: Shell,
    private readonly pages: Pages,
    kept?: KeptPages["boxes"],
  ) {
    this.last = kept?.last ?? 0;
    this.trusted = new Set(kept?.trusted);
    for (const { page: id, box, from } of kept?.open ?? []) {
      const page = pages.find(id);
      if (page !== undefined) this.add({ page, box, from });
    }
    const heard = shell.life.to(app);
    heard.on("login", (event, contents, _details, { host, realm, isProxy }, answer) => {
      const page = pages.pageOf(contents);
      if (!page || page.claude) return;
      event.preventDefault();
      const text = realm === "" ? "" : `It says: ${realm}`;
      this.show(page, { kind: "sign_in", title: `Sign in to ${isProxy ? "the proxy " : ""}${host}`, text, yes: "Sign in", no: "Cancel" }, { kind: "login", answer });
    });
    heard.on("certificate-error", (event, contents, url, _error, certificate, answer, isMainFrame) => {
      const page = pages.pageOf(contents);
      if (page === undefined) return;
      const name = trustOf(url, certificate);
      if (this.trusted.has(name)) {
        event.preventDefault();
        answer(true);
      } else if (isMainFrame) page.untrusted = isAtHome(new URL(url).hostname) ? name : undefined;
    });
  }

  keep(): KeptPages["boxes"] {
    return { last: this.last, open: this.open.map(({ page, box, from }) => ({ page: page.id, box, from })), trusted: this.trusted };
  }

  private show(page: OpenPage, box: Omit<PageBox, "id">, from: BoxFrom) {
    this.add({ page, box: { ...box, id: ++this.last }, from });
    this.tell(page);
  }

  private add(one: Open) {
    this.open.push(one);
    if (one.from.kind === "failed") one.page.unfail = () => this.end(one, undefined);
  }

  /** No answer: it was closed. */
  private answered({ page, from }: Open, given: BoxAnswer | undefined) {
    switch (from.kind) {
      case "login":
        return given?.accept ? from.answer(given.user, given.password) : from.answer();
      case "dialog":
        return given !== undefined && from.answer(given.accept, given.text ?? "");
      case "leave":
        page.asksToLeave = false;
        if (!given?.accept) return;
        page.leaves = true;
        return from.again?.();
      case "failed":
        page.unfail = undefined;
        if (given === undefined) return;
        if (!given.accept && from.refused !== undefined) this.trusted.add(from.refused);
        return page.act("reload");
    }
  }

  private end(one: Open, answer: BoxAnswer | undefined) {
    if (!this.open.includes(one)) return;
    this.open = this.open.filter((other) => other !== one);
    this.tell(one.page);
    this.answered(one, answer);
  }

  /** One at a time, in the order they came. */
  private tell(page: OpenPage) {
    const first = this.open.find((one) => one.page === page);
    this.shell.emit("feresa://browser/box", { page: page.id, box: first?.box ?? null });
    this.changed(page);
  }

  /** The first that a phone is asked too: it says itself that a page did not open. */
  asks(page: OpenPage): PageBox | undefined {
    return this.open.find((one) => one.page === page && one.box.kind !== "failed")?.box;
  }

  /** A page stands still until its own message is answered. */
  stops(page: OpenPage) {
    return this.open.some((one) => one.page === page && one.from.kind === "dialog");
  }

  answer(id: number, answer: BoxAnswer) {
    const one = this.open.find(({ box }) => box.id === id);
    if (one !== undefined) this.end(one, answer);
  }

  has(page: OpenPage) {
    return this.open.some((one) => one.page === page);
  }

  endAll(page: OpenPage, kind?: BoxFrom["kind"]) {
    for (const one of this.open.filter((one) => one.page === page && (kind === undefined || one.from.kind === kind))) this.end(one, undefined);
  }

  /** `alert`, `confirm`, `prompt`, and the question before it is left. */
  listen(page: OpenPage) {
    const { contents } = page;
    type Dialog = { frame?: { origin?: string; url?: string } | null; dialogType: string; messageText: string; defaultPromptText: string };
    const internal = page.life.to(contents) as unknown as {
      on(event: "-run-dialog", handler: (dialog: Dialog, answer: (accept: boolean, text: string) => void) => void): void;
      on(event: "-cancel-dialogs", handler: () => void): void;
    };
    contents.removeAllListeners("-run-dialog" as "destroyed");
    internal.on("-run-dialog", ({ frame, dialogType, messageText, defaultPromptText }, answer) => {
      if (isOfPrinting(messageText)) {
        page.prints = defaultPromptText !== "";
        return answer(true, "");
      }
      if (isOfStores(messageText)) {
        const kept = this.pages.stores.answer(page, frame?.url, messageText, defaultPromptText);
        return answer(kept !== undefined, kept ?? "");
      }
      if (isOfFiles(messageText)) {
        void this.pages.asking.files.hear(page, frame?.origin, defaultPromptText).catch((error: Error) => console.error(`a page was not answered about its files: ${error.message}`));
        return answer(true, "");
      }
      // Claude's own tools answer it over the page's line.
      if (page.claude) return;
      const origin = frame?.origin;
      const site = origin?.startsWith("http") ? new URL(origin).host : "This page";
      const kind = dialogType === "alert" || dialogType === "prompt" ? dialogType : "confirm";
      const more = { ...(kind === "alert" ? {} : { no: "Cancel" }), ...(kind === "prompt" ? { value: defaultPromptText } : {}) };
      this.show(page, { kind, title: `${site} says`, text: messageText, yes: "OK", ...more }, { kind: "dialog", answer });
    });
    contents.removeAllListeners("-cancel-dialogs" as "destroyed");
    const closeAll = () => this.endAll(page, "dialog");
    internal.on("-cancel-dialogs", closeAll);
    // Also when it was answered over the DevTools protocol.
    page.cdp.on((method) => method === "Page.javascriptDialogClosed" && closeAll());
    page.life.to(contents).on("will-prevent-unload", (event) => {
      if (page.leaves) return event.preventDefault();
      if (page.claude || page.asksToLeave) return;
      page.asksToLeave = true;
      // The answer is due at once, so the page stays, and leaves once more after a yes.
      this.show(page, { kind: "leave", title: "Leave this page?", text: "What you changed on it may not be saved.", yes: "Leave", no: "Stay" }, { kind: "leave", again: page.wentLast });
    });
  }

  failed(page: OpenPage, code: number, words: string) {
    page.unfail?.();
    const refused = isCertificates(code) ? page.untrusted : undefined;
    const text = isCertificates(code)
      ? "The site could not prove who it is. Somebody may be reading along, so do not type anything there that must stay secret."
      : (REASONS[code] ?? `The browser says ${words || code}.`);
    const anyway = refused === undefined ? {} : { no: "Open anyway" };
    this.show(page, { kind: "failed", title: "This page did not open", text, yes: "Try again", ...anyway }, { kind: "failed", refused });
  }

  readonly commands: Commands = {
    browser_box_answer: ({ id, answer }: { id: number; answer: BoxAnswer }) => this.answer(id, answer),
  };
}

const trustOf = (url: string, { fingerprint }: Certificate) => `${new URL(url).host} ${fingerprint}`;
