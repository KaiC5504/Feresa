import { setTimeout as sleep } from "node:timers/promises";
import type { PageTask } from "../src/protocol/PageTask";
import { Focus } from "./claude/focus";
import { CLOSED, Hand, handIn, lastCall, short, type Used, world } from "./claude/hand";
import type { SharedTools } from "./claude/types";
import { WORLD } from "./claude/typing";
import { goesOnWith, knownOf, workOf } from "./claude/work";
import type { KeptClaude } from "./kept";
import { native } from "./native";
import type { Page, Pages } from "./pages";
import { isOfStores } from "./pages/stores";
import { isOfPrinting } from "./pages/watch";
import type { Commands, Shell } from "./shell";

/** The browser sends up to three pictures ahead of this, so about four a second reach the interface. */
const PICTURE_EVERY = 800;
const PICTURE_SIDE = 720;

type Dialog = { type: string; message: string };
type Frame = { data: string; sessionId: number };
type Request = { requestId: string; frameId?: string; type?: string };

/** What Claude does in the pages, and the pictures of it the interface shows. */
export class Claude {
  /** The one page the interface wants pictures of. */
  private pictured: string | undefined;
  private readonly focus: Focus;

  constructor(
    private readonly shell: Shell,
    private readonly pages: Pages,
    private readonly tools: SharedTools,
    kept?: KeptClaude,
  ) {
    this.focus = new Focus(shell, pages);
    this.commands = { ...this.commands, ...this.focus.commands };
    pages.toClaude = (page, text) => workOf(page).kept.note(text);
    this.pictured = kept?.pictured;
    for (const { page: id, ...work } of kept?.works ?? []) {
      const page = pages.find(id);
      if (page !== undefined) goesOnWith(page, work);
    }
    for (const page of pages.all()) if (page.claude) this.listen(page);
  }

  keep(): KeptClaude {
    const works = this.pages.all().flatMap((page) => {
      const work = knownOf(page);
      return work === undefined ? [] : [{ page: page.id, kept: work.kept.keep(), documents: work.documents }];
    });
    return { pictured: this.pictured, works };
  }

  /** The page stays live wherever it is, until `rest`. */
  private begin(page: Page) {
    if (page.claude) return;
    page.claude = true;
    page.wake();
    const { contents, cdp } = page;
    workOf(page).kept.turnOn(true);
    this.listen(page);
    contents.setBackgroundThrottling(false);
    cdp.tell("Emulation.setFocusEmulationEnabled", { enabled: true });
    this.tools.setMouse(page.id);
    page.tell();
    this.picture(page.id);
  }

  private listen(page: Page) {
    const { contents, cdp } = page;
    const { kept, documents } = workOf(page);
    const life = page.life.part();
    const newDocument = () => {
      kept.newDocument();
      documents.clear();
    };
    const heard = life.to(contents);
    heard.on("did-navigate", newDocument);
    heard.on("render-process-gone", newDocument);
    const ends = [
      cdp.on((method, params, session) => {
        if (session === undefined) this.heard(page, method, params);
      }),
      // Only what is told of a request is wanted, not what came.
      cdp.turnOn("Network", { maxTotalBufferSize: 1000, maxResourceBufferSize: 1000 }),
      cdp.turnOn("Page"),
    ];
    page.work.release = () => {
      kept.turnOn(false);
      if (!contents.isDestroyed()) {
        contents.setBackgroundThrottling(true);
        cdp.tell("Page.stopScreencast");
        cdp.tell("Page.setInterceptFileChooserDialog", { enabled: false });
        cdp.tell("Emulation.setFocusEmulationEnabled", { enabled: false });
      }
      for (const end of ends) end();
      life.end();
    };
  }

  private rest(page: Page) {
    if (!page.claude) return;
    page.claude = false;
    page.work.turn++;
    void lastCall(page, "rest()").catch(() => {});
    page.work.release?.();
    page.work.release = undefined;
    this.tools.setMouse(page.id);
    page.tell();
  }

  private heard(page: Page, method: string, told: never) {
    const { kept, documents } = workOf(page);
    switch (method) {
      case "Page.screencastFrame":
        return this.show(page, told);
      case "Page.javascriptDialogOpening":
        return this.answer(page, told);
      case "Page.fileChooserOpened":
        return void this.wantsFile(page, told).catch(() => {});
      case "Target.attachedToTarget": {
        // The rest of a document that goes to a process of its own is told there.
        const { targetInfo } = told as { targetInfo: { targetId: string } };
        const requestId = documents.get(targetInfo.targetId);
        if (requestId !== undefined) kept.network("Network.loadingFinished", { requestId });
        return;
      }
      case "Network.requestWillBeSent": {
        const { requestId, frameId, type } = told as Request;
        if (type === "Document" && frameId !== undefined) documents.set(frameId, requestId);
        return kept.network(method, told);
      }
      case "Network.responseReceived":
      case "Network.loadingFinished":
      case "Network.loadingFailed":
        return kept.network(method, told);
      case "Runtime.consoleAPICalled":
      case "Runtime.exceptionThrown":
      case "Log.entryAdded":
        return kept.word(method, told);
    }
  }

  private answer(page: Page, { type, message }: Dialog) {
    if (isOfPrinting(message) || isOfStores(message)) return;
    const { kept, saysYes } = workOf(page);
    const accept = type === "alert" || saysYes;
    // On one line and in its quotes, so that a page cannot write words that seem to be Feresa's.
    const said = short(message.split(/\s+/).join(" ").trim().replaceAll('"', "'"), 500);
    if (type === "alert") kept.note(`The page said: "${said}".`);
    else if (accept) kept.note(`The page asked "${said}" and got a Yes.`);
    else if (type === "beforeunload")
      kept.note("The page warned that something on it is not saved, and was kept open. To leave it all the same, do it again with text yes.");
    else kept.note(`The page asked "${said}" and got a No. For a Yes, do it again with text yes.`);
    page.cdp.tell("Page.handleJavaScriptDialog", { accept });
  }

  private async wantsFile(page: Page, { backendNodeId }: { backendNodeId: number }) {
    const { cdp } = page;
    const executionContextId = await world(page, WORLD, (method, params) => cdp.send(method, params));
    const { object } = await cdp.send<{ object: { objectId: string } }>("DOM.resolveNode", { backendNodeId, executionContextId });
    const { result } = await cdp.send<{ result: { value?: string } }>("Runtime.callFunctionOn", {
      objectId: object.objectId,
      functionDeclaration: `function () { return ${handIn(page)}.nameOf(this); }`,
      returnByValue: true,
    });
    if (result.value !== undefined) workOf(page).kept.note(`The page asks for a file: type its full path into ${result.value}.`);
  }

  private show(page: Page, { data, sessionId }: Frame) {
    this.shell.emit("feresa://browser/picture", { id: page.id, data });
    void sleep(PICTURE_EVERY).then(() => page.cdp.tell("Page.screencastFrameAck", { sessionId }));
  }

  /** Asked again the browser sends one at once, also when nothing moves. */
  private picture(id: string) {
    const page = this.pages.find(id);
    if (page === undefined || !page.claude || this.pictured !== id) return;
    page.cdp.tell("Page.startScreencast", { format: "jpeg", quality: 60, maxWidth: PICTURE_SIDE, maxHeight: PICTURE_SIDE });
  }

  private use(id: string, task: PageTask): Promise<Used> {
    const page = this.pages.find(id);
    if (page === undefined) throw new Error(CLOSED);
    this.begin(page);
    const around = {
      focus: this.focus,
      tools: this.tools,
      close: () => this.shell.emit("feresa://browser/closed", id),
      picture: () => this.picture(id),
      isMinimised: () => this.shell.window?.isMinimized() ?? false,
    };
    return new Hand(page, around, page.work.turn).run(task);
  }

  readonly commands: Commands = {
    browser_address: async ({ workdir, written }: { workdir: string; written: string }) => {
      const url = await native.addressWritten(workdir, written);
      if (url === null) throw new Error(`${written} is not the address of a page, or a file that is on this computer.`);
      return url;
    },
    browser_use: ({ id, task }: { id: string; task: PageTask }) => this.use(id, task),
    /** Claude has finished with a page, or the owner took it over. */
    browser_rest: ({ id }: { id: string }) => {
      const page = this.pages.find(id);
      if (page !== undefined) this.rest(page);
    },
    /** Pictures of this page come as events while Claude works in it. */
    browser_picture: ({ id }: { id: string | null }) => {
      const before = this.pictured;
      if (before === (id ?? undefined)) return;
      this.pictured = id ?? undefined;
      if (before !== undefined) this.pages.find(before)?.cdp.tell("Page.stopScreencast");
      if (id !== null) this.picture(id);
    },
  };
}
