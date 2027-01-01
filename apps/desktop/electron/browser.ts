import { session } from "electron";
import { Claude } from "./claude";
import { FromChrome } from "./fromChrome";
import type { KeptBrowser } from "./kept";
import { Live } from "./live";
import { PARTITION, Pages } from "./pages";
import type { Commands, Shell } from "./shell";
import { SignIns } from "./signIns";
import { Tools } from "./tools";

/** All that drives the web pages of this window. */
export class Browser {
  readonly pages: Pages;
  readonly signIns: SignIns;
  readonly commands: Commands;
  private readonly fromChrome: FromChrome;
  private readonly tools: Tools;
  private readonly claude: Claude;
  private readonly live: Live;

  constructor(shell: Shell, kept?: KeptBrowser) {
    this.signIns = new SignIns(shell, kept?.signIns);
    this.fromChrome = new FromChrome(shell, this.signIns, kept?.copied);
    this.pages = new Pages(shell, kept?.pages);
    this.tools = new Tools(shell, this.pages, kept?.tools);
    this.claude = new Claude(shell, this.pages, this.tools, kept?.claude);
    this.live = new Live(shell, this.pages, this.tools, this.claude.focus);
    this.claude.pointed = (page, at) => this.live.pointed(page, at);
    // The program before ended them.
    if (kept !== undefined) shell.emit("feresa://browser/live-over", null);
    this.commands = {
      ...this.pages.commands,
      ...this.tools.commands,
      ...this.claude.commands,
      ...this.live.commands,
      ...this.signIns.commands,
      ...this.fromChrome.commands,
      ...this.signIns.around(this.pages.commands),
      window_zoom: ({ factor }: { factor: number }) => {
        this.pages.zoomWindow(factor);
        this.tools.drawAgain();
      },
    };
    // Chromium writes these a few seconds late, and may not get those.
    shell.beforeExit(() => session.fromPartition(PARTITION).flushStorageData());
  }

  get isSettled() {
    return this.signIns.isSettled && this.fromChrome.isSettled && this.pages.isSettled;
  }

  keep(): KeptBrowser {
    this.live.endAll();
    return {
      signIns: this.signIns.keep(),
      copied: this.fromChrome.copied,
      pages: this.pages.keep(),
      tools: this.tools.keep(),
      claude: this.claude.keep(),
    };
  }
}
