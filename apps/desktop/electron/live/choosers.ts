import type { LookedAskKind } from "../../src/protocol/LookedAskKind";
import type { Cdp } from "../cdp";
import type { Life } from "../life";
import type { OpenPage } from "../pages/page";
import { DROPS } from "../pages/pickers";
import { sessionsOf } from "./everywhere";

/** A page opens its file dialog within this time of the tap. */
const OPENS_WITHIN = 1_000;

type Opened = { mode: "selectSingle" | "selectMultiple"; backendNodeId?: number };
type About = { accept: string; folder: boolean; handles: boolean };
/** `handles` when it stands for a picker that wants file handles (`pages/pickers.ts`), not files in a field. */
export type Chooser = { session: string | undefined; node: number; handles: boolean; what: Extract<LookedAskKind, { kind: "files" }> };

const ABOUT = `function () { return { accept: String(this.accept), folder: this.webkitdirectory === true, handles: this.dataset?.feresa === "handles" }; }`;
const STATE = "function () { return this.dataset.feresa; }";
const hears = (event: string) => `function () { this.dispatchEvent(new Event("${event}", { bubbles: true })); }`;

/** Drops the files at a place as far from the left as from the top. */
export async function dropFiles(cdp: Cdp, session: string | undefined, files: string[], at: number) {
  const drop = { x: at, y: at, data: { items: [], files, dragOperationsMask: 1 } };
  for (const type of ["dragEnter", "dragOver", "drop"]) await cdp.send("Input.dispatchDragEvent", { type, ...drop }, session);
}

/** The file dialogs that taps open, which would else stand on the PC's screen, where nobody may be. */
export class Choosers {
  private ends: (() => void) | undefined;

  constructor(
    private readonly page: OpenPage,
    private readonly life: Life,
    opened: (chooser: Chooser) => void,
  ) {
    const deaf = page.cdp.on((method, { mode, backendNodeId: node }: Opened, session) => {
      // One that Claude's click opened is its own to fill. Without a node it is of no field.
      if (method !== "Page.fileChooserOpened" || page.claude || node === undefined) return;
      void this.about({ node, session }).then(({ accepts, folder, handles }) => {
        if (!life.isOver) opened({ session, node, handles, what: { kind: "files", several: mode === "selectMultiple" && !folder, accepts, folder } });
      });
    });
    life.then(() => {
      deaf();
      if (this.ends !== undefined) this.catches(false);
    });
  }

  private catches(enabled: boolean) {
    if (!enabled && this.page.claude) return;
    for (const session of sessionsOf(this.page.cdp)) this.page.cdp.tell("Page.setInterceptFileChooserDialog", { enabled }, session);
  }

  expect() {
    this.ends?.();
    this.catches(true);
    this.ends = this.life.after(OPENS_WITHIN, () => {
      this.ends = undefined;
      this.catches(false);
    });
  }

  private async on<T>({ node, session }: Pick<Chooser, "node" | "session">, functionDeclaration: string): Promise<T | undefined> {
    const { cdp } = this.page;
    try {
      const { object } = await cdp.send<{ object: { objectId: string } }>("DOM.resolveNode", { backendNodeId: node }, session);
      const { objectId } = object;
      const { result } = await cdp.send<{ result: { value?: T } }>("Runtime.callFunctionOn", { objectId, functionDeclaration, returnByValue: true }, session);
      cdp.tell("Runtime.releaseObject", { objectId }, session);
      return result.value;
    } catch {
      return undefined;
    }
  }

  private async about(chooser: Pick<Chooser, "node" | "session">) {
    const { accept = "", folder = false, handles = false } = (await this.on<About>(chooser, ABOUT)) ?? {};
    const accepts = (typeof accept === "string" ? accept : "").slice(0, 2_000).split(",").map((one) => one.trim());
    return { accepts: accepts.filter((one) => one !== ""), folder, handles };
  }

  /** The page hears that none was picked. */
  async cancel(chooser: Chooser) {
    await this.on(chooser, hears("cancel"));
  }

  async give(chooser: Chooser, files: string[], scale: number) {
    const { session, node, handles } = chooser;
    try {
      if (!handles) return await this.page.cdp.send<void>("DOM.setFileInputFiles", { files, backendNodeId: node }, session);
      await this.drop(chooser, files, scale);
      if ((await this.on<string>(chooser, STATE)) !== "taken") throw new Error("nothing took the drop");
    } catch {
      if (handles) await this.cancel(chooser);
      throw new Error("The page takes no file there any more. Tap it again.");
    }
  }

  private async drop(chooser: Chooser, files: string[], scale: number) {
    await this.on(chooser, hears(DROPS));
    // Something else of the page would get the files.
    if ((await this.on<string>(chooser, STATE)) !== "ready") throw new Error("the page is covered");
    await dropFiles(this.page.cdp, chooser.session, files, 5 * scale);
  }
}
