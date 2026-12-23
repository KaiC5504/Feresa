import type { Session, WebContents } from "electron";
import { shell as system } from "electron";
import type { SitePermission } from "../../src/browser/shell";
import type { Commands, Shell } from "../shell";
import type { OpenPage } from "./page";
import { type PageAsks, rust, type SitePermissions, type Wanted } from "./native";

/** A script can cause a hundred a second. */
const NOTICE_AGAIN_AFTER = 5_000;
const KINDS: Record<string, SitePermission> = { geolocation: "location", notifications: "notifications", "clipboard-read": "clipboard" };
/** They show in the page, or need its click. */
const HARMLESS = new Set(["fullscreen", "automatic-fullscreen", "pointerLock", "keyboardLock", "clipboard-sanitized-write"]);

/** What pages ask the owner for. An ask that ends in any other way than his answer is a no. */
export class Asking {
  private readonly asks: PageAsks = new rust.PageAsks();
  private readonly tickets = new Map<number, (allow: boolean) => void>();
  private last = 0;
  private noticedAt = 0;
  private kept: SitePermissions | undefined;

  constructor(
    private readonly shell: Shell,
    private readonly folder: string,
    private readonly pageOf: (contents: WebContents | null) => OpenPage | undefined,
    private readonly toClaude: (page: OpenPage, text: string) => void,
  ) {}

  private get decided() {
    return (this.kept ??= new rust.SitePermissions(this.folder));
  }

  guard(pages: Session) {
    pages.setPermissionCheckHandler((_contents, permission, origin, { mediaType, securityOrigin }) => {
      if (HARMLESS.has(permission)) return true;
      const kind = permission === "media" ? (mediaType === "video" ? "camera" : mediaType === "audio" ? "microphone" : undefined) : KINDS[permission];
      const site = rust.siteOf(securityOrigin || origin);
      return kind !== undefined && site !== null && this.decided.isAllowed(site, kind) === true;
    });
    pages.setPermissionRequestHandler((contents, permission, answer, details) => {
      const page = this.pageOf(contents);
      if (HARMLESS.has(permission)) return answer(true);
      if (page === undefined) return answer(false);
      if (permission === "openExternal") {
        answer(false);
        const { externalURL = "", requestingUrl } = details as { externalURL?: string; requestingUrl: string };
        return this.program(page, externalURL, requestingUrl);
      }
      const { mediaTypes = [], securityOrigin } = details as { mediaTypes?: string[]; securityOrigin?: string };
      const kinds = permission === "media" ? mediaTypes.map((type): SitePermission => (type === "video" ? "camera" : "microphone")) : [KINDS[permission]];
      const site = rust.siteOf(securityOrigin || details.requestingUrl);
      if (site === null || kinds.length === 0) return answer(false);
      void Promise.all(kinds.map((kind) => kind !== undefined && this.permission(page, site, kind))).then((all) => answer(all.every(Boolean)));
    });
  }

  private async permission(page: OpenPage, site: string, permission: SitePermission): Promise<boolean> {
    const known = this.decided.isAllowed(site, permission);
    if (known !== null) return known;
    let decided = false;
    const allow = await this.ask(page, { page: page.id, site, permission, byOwner: page.byOwner() }, () => (decided = true));
    // Every file has the same site, so an answer for one must not be kept for all.
    if (decided && site.startsWith("http")) {
      try {
        this.decided.set(site, permission, allow);
      } catch (error) {
        console.error(`an answer to a page was not kept: ${(error as Error).message}`);
      }
    }
    return allow;
  }

  program(page: OpenPage, address: string, from: string) {
    const site = rust.siteOf(from);
    if (site === null) return;
    try {
      const program = rust.outsideProgram(address);
      void this.ask(page, { page: page.id, site, scheme: program.scheme, byOwner: page.byOwner() }).then((allow) => {
        if (allow) system.openExternal(program.address).catch((error: Error) => this.notice(error.message));
      });
    } catch (error) {
      this.noticeNowAndThen((error as Error).message);
    }
  }

  private ask(page: OpenPage, wanted: Wanted, answered = () => {}): Promise<boolean> {
    return new Promise((resolve) => {
      const ticket = ++this.last;
      this.tickets.set(ticket, (allow) => {
        if (this.answering) answered();
        resolve(allow);
      });
      const ask = this.asks.add(wanted, ticket);
      if (ask !== null) {
        this.toClaude(page, "The page asks for something only the owner can allow, on its tab.");
        this.shell.emit("feresa://browser/ask", ask);
      }
      this.pass();
    });
  }

  /** The owner's own answer is on its way to who waits for it. */
  private answering = false;

  private pass() {
    for (const { ticket, allow } of this.asks.takeAnswers()) {
      this.tickets.get(ticket)?.(allow);
      this.tickets.delete(ticket);
    }
  }

  /** The page shows another document, or none. */
  end(page: string) {
    for (const ask of this.asks.end(page)) this.shell.emit("feresa://browser/ask_gone", ask);
    this.pass();
  }

  notice(text: string) {
    this.shell.emit("feresa://browser/notice", text);
  }

  noticeNowAndThen(text: string) {
    if (Date.now() - this.noticedAt <= NOTICE_AGAIN_AFTER) return;
    this.noticedAt = Date.now();
    this.notice(text);
  }

  readonly commands: Commands = {
    browser_answer: ({ ask, allow }: { ask: number; allow: boolean }) => {
      this.answering = true;
      this.asks.answer(ask, allow);
      this.pass();
      this.answering = false;
    },
    browser_permissions: ({ site }: { site: string }) => this.decided.of(site),
    browser_set_permission: ({ site, permission, allowed }: { site: string; permission: SitePermission; allowed: boolean | null }) =>
      this.decided.set(site, permission, allowed),
  };
}
