import { join } from "node:path";
import { nativeAs } from "./native";
import type { Commands, Shell } from "./shell";
import type { SignIns } from "./signIns";
import { installDir } from "./updates";

/** As `crates/shell-node/src/from_chrome.rs` gives them. The cookies are never shown or logged. */
interface Copies {
  fromChromeListen(program: string): void;
  fromChromeSetUp(program: string): Promise<string>;
  fromChromeCookies(): object[];
  fromChromeDone(answer: object | null): { came: number; missed: number } | null;
}

const copies = nativeAs<Copies>();

/** Only the installed program stays in one place, where Chrome can find it. */
const program = installDir === undefined ? undefined : join(installDir, "feresa.exe");

/** Puts the cookies that Feresa's extension in Chrome sends into the browser. */
export class FromChrome {
  private copied: { came: number; missed: number } | undefined;

  constructor(
    private readonly shell: Shell,
    private readonly signIns: SignIns,
  ) {
    if (program === undefined) return;
    shell.on("chrome/cookies", () => void this.take());
    copies.fromChromeListen(program);
  }

  readonly commands: Commands = {
    browser_from_chrome: () => {
      if (program === undefined) throw new Error("Only an installed Feresa can be reached from Chrome.");
      return copies.fromChromeSetUp(program);
    },
  };

  /** Two copies before the owner is back are told once, as the last one. */
  private tell() {
    if (this.copied !== undefined) this.shell.emit("feresa://browser/copied", this.copied);
    this.copied = undefined;
  }

  private async take() {
    const answer = await this.signIns.putIn(() => copies.fromChromeCookies()).catch(() => null);
    const copied = copies.fromChromeDone(answer);
    if (copied === null) return;
    const { window } = this.shell;
    this.copied = copied;
    // The owner is still in Chrome, and what Feresa shows goes away by itself.
    if (window === undefined || window.isFocused() || this.shell.noFocus) this.tell();
    else window.once("focus", () => this.tell());
  }
}
