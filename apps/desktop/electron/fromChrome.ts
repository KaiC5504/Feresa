import { join } from "node:path";
import type { KeptBrowser } from "./kept";
import { nativeAs } from "./native";
import type { Commands, Shell } from "./shell";
import type { SignIns } from "./signIns";
import { installDir } from "./updates";

/** As `crates/shell-node/src/from_chrome.rs` gives them. The cookies are never shown or logged. */
interface Copies {
  fromChromeListen(program: string): void;
  fromChromeSetUp(program: string): Promise<string>;
  fromChromeCookies(copy: number): object[];
  /** Null for a copy that failed or took too long. */
  fromChromeDone(copy: number, answer: object | null): { came: number; missed: number } | null;
}

const copies = nativeAs<Copies>();

/** Only the installed program stays in one place, where Chrome can find it. */
const program = installDir === undefined ? undefined : join(installDir, "feresa.exe");

/** Puts the cookies that Feresa's extension in Chrome sends into the browser. */
export class FromChrome {
  private taking = 0;

  /** `copied`: what the owner has yet to be told. */
  constructor(
    private readonly shell: Shell,
    private readonly signIns: SignIns,
    public copied?: KeptBrowser["copied"],
  ) {
    this.tellInFeresa();
    if (program === undefined) return;
    shell.on<number>("chrome/cookies", (copy) => void this.take(copy));
    copies.fromChromeListen(program);
  }

  readonly commands: Commands = {
    browser_from_chrome: () => {
      if (program === undefined) throw new Error("Only an installed Feresa can be reached from Chrome.");
      return copies.fromChromeSetUp(program);
    },
  };

  get isSettled() {
    return this.taking === 0;
  }

  /** Two copies before the owner is back are told once, as the last one. */
  private tell() {
    if (this.copied !== undefined) this.shell.emit("feresa://browser/copied", this.copied);
    this.copied = undefined;
  }

  private async take(copy: number) {
    this.taking++;
    try {
      const answer = await this.signIns.putIn(() => copies.fromChromeCookies(copy)).catch(() => null);
      const copied = copies.fromChromeDone(copy, answer);
      if (copied === null) return;
      this.copied = copied;
      this.tellInFeresa();
    } finally {
      this.taking--;
    }
  }

  private tellInFeresa() {
    if (this.copied === undefined) return;
    const { life, window } = this.shell;
    // The owner is still in Chrome, and what Feresa shows goes away by itself.
    if (window === undefined || window.isFocused() || this.shell.noFocus) this.tell();
    else life.to(window).once("focus", () => this.tell());
  }
}
