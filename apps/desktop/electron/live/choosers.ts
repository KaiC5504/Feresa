import type { LookedAskKind } from "../../src/protocol/LookedAskKind";
import type { Life } from "../life";
import type { OpenPage } from "../pages/page";
import { sessionsOf } from "./everywhere";

/** A page opens its file dialog within this time of the tap. */
const OPENS_WITHIN = 1_000;

type Opened = { mode: "selectSingle" | "selectMultiple"; backendNodeId?: number };
export type Chooser = { session: string | undefined; node: number; what: Extract<LookedAskKind, { kind: "files" }> };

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
      void this.accepted(node, session).then((accepts) => life.isOver || opened({ session, node, what: { kind: "files", several: mode === "selectMultiple", accepts } }));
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

  private async accepted(backendNodeId: number, session: string | undefined): Promise<string[]> {
    const { cdp } = this.page;
    try {
      const { object } = await cdp.send<{ object: { objectId: string } }>("DOM.resolveNode", { backendNodeId }, session);
      const { objectId } = object;
      const { result } = await cdp.send<{ result: { value?: unknown } }>("Runtime.callFunctionOn", { objectId, functionDeclaration: "function () { return this.accept; }", returnByValue: true }, session);
      cdp.tell("Runtime.releaseObject", { objectId }, session);
      return typeof result.value === "string" ? result.value.slice(0, 2_000).split(",").map((one) => one.trim()).filter((one) => one !== "") : [];
    } catch {
      return [];
    }
  }

  async give({ session, node }: Chooser, files: string[]) {
    await this.page.cdp.send("DOM.setFileInputFiles", { files, backendNodeId: node }, session).catch(() => {
      throw new Error("The page takes no file there any more. Tap it again.");
    });
  }
}
