import { setTimeout as sleep } from "node:timers/promises";
import type { Event, Input } from "electron";
import type { Pages } from "../pages";
import type { Shell } from "../shell";
import { isFeresas } from "../pages/native";
import type { OpenPage } from "../pages/page";
import { pressAgain } from "./keyboard";

/** The interface may be busy; Claude then goes on without it. */
const ANSWERS_WITHIN = 300;

/**
 * A press of the mouse in a page takes the keyboard of the whole window there, whoever sent it. This
 * gives it back to where the owner has it, and with it what they typed meanwhile.
 */
export class Focus {
  private asked = 0;
  private readonly waiting = new Map<number, (holder: string | null) => void>();

  constructor(
    private readonly shell: Shell,
    private readonly pages: Pages,
  ) {}

  /** The keyboard goes back while the page still answers `press`, which can take as long as it likes. */
  async kept(page: OpenPage, press: () => Promise<void>, release: () => Promise<void>) {
    // The id of the page that has the keyboard, or "" for the interface.
    const holder = await this.ask(page.id, "look");
    if (holder === null || holder === page.id) {
      await press();
      return release();
    }
    const typed: Input[] = [];
    const catches = (event: Event, input: Input) => {
      if (input.type !== "keyDown") return;
      event.preventDefault();
      // Feresa's own is heard from here too.
      if (!isFeresas(input)) typed.push(input);
    };
    const give = async (how: "give" | "check") => {
      await this.ask(page.id, how);
      const to = holder === "" ? this.shell.window?.webContents : this.pages.find(holder)?.contents;
      for (const input of typed.splice(0)) if (to !== undefined && !to.isDestroyed()) pressAgain(to, input);
    };
    page.contents.prependListener("before-input-event", catches);
    try {
      const pressed = press();
      pressed.catch(() => {});
      await give("give");
      await pressed;
      await release();
      await give("check");
    } finally {
      page.contents.off("before-input-event", catches);
    }
  }

  private async ask(page: string, how: "look" | "give" | "check"): Promise<string | null> {
    const ask = ++this.asked;
    const told = new Promise<string | null>((resolve) => this.waiting.set(ask, resolve));
    this.shell.emit("feresa://browser/focus", { ask, page, how });
    try {
      return await Promise.race([told, sleep(ANSWERS_WITHIN, null)]);
    } finally {
      this.waiting.delete(ask);
    }
  }

  readonly commands = {
    browser_focus_told: ({ ask, holder }: { ask: number; holder: string | null }) => this.waiting.get(ask)?.(holder),
  };
}
