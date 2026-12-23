import { setTimeout as sleep } from "node:timers/promises";
import type { PageTask } from "../src/protocol/PageTask";
import { use } from "./hand";
import { native } from "./native";
import { type Pages, STILL_WITHIN } from "./pages";
import type { Commands, Shell } from "./shell";

const PICTURE_EVERY = 300;
const PICTURE_SIDE = 640;

/** What Claude does in the pages, and the pictures of it the interface shows. */
export class Claude {
  private pictured: string | undefined;

  constructor(
    private readonly shell: Shell,
    private readonly pages: Pages,
  ) {}

  private async show(id: string | undefined) {
    if (this.pictured === id) return;
    this.pictured = id;
    while (id !== undefined && this.pictured === id) {
      const page = this.pages.find(id);
      if (page === undefined) return;
      const image = await Promise.race([page.contents.capturePage().catch(() => undefined), sleep(STILL_WITHIN)]);
      if (image !== undefined && !image.isEmpty() && this.pictured === id) {
        const { width, height } = image.getSize();
        const small = width > height ? { width: Math.min(width, PICTURE_SIDE) } : { height: Math.min(height, PICTURE_SIDE) };
        this.shell.emit("feresa://browser/picture", { id, data: image.resize(small).toJPEG(60).toString("base64") });
      }
      await sleep(PICTURE_EVERY);
    }
  }

  readonly commands: Commands = {
    browser_address: async ({ workdir, written }: { workdir: string; written: string }) => {
      const url = await native.addressWritten(workdir, written);
      if (url === null) throw new Error(`${written} is not the address of a page, or a file that is on this computer.`);
      return url;
    },
    browser_use: async ({ id, task }: { id: string; task: PageTask }) => {
      const page = this.pages.get(id);
      page.work.release ??= page.cdp.hold();
      page.claude = true;
      return use(page, task, () => this.shell.emit("feresa://browser/closed", id));
    },
    browser_rest: ({ id }: { id: string }) => {
      const page = this.pages.find(id);
      if (page === undefined) return;
      page.claude = false;
      page.work.turn++;
      page.work.release?.();
      page.work.release = undefined;
    },
    browser_picture: ({ id }: { id: string | null }) => void this.show(id ?? undefined),
    browser_tools: () => undefined,
  };
}
