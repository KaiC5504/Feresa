import type { Session } from "electron";
import { shell as system } from "electron";
import type { SitePermission } from "../../src/browser/shell";
import type { KeptPages, Ticket } from "../kept";
import type { Pages } from "../pages";
import { type Commands, ORIGIN, type Shell } from "../shell";
import type { OpenPage } from "./page";
import { type PageAsks, rust, type SitePermissions, type Wanted } from "./native";
import { type FileDetails, Picked } from "./picked";

/** A script can cause a hundred a second. */
const NOTICE_AGAIN_AFTER = 5_000;
const KINDS: Record<string, SitePermission> = { geolocation: "location", notifications: "notifications", "clipboard-read": "clipboard" };
/** They show in the page, or need its click. */
const HARMLESS = new Set(["fullscreen", "automatic-fullscreen", "pointerLock", "keyboardLock", "clipboard-sanitized-write"]);

/** What pages ask the owner for. An ask that ends in any other way than his answer is a no. */
export class Asking {
  private readonly asks: PageAsks;
  private readonly tickets: Map<number, Ticket>;
  private last: number;
  private noticedAt: number;
  private kept: SitePermissions | undefined;
  readonly files: Picked;

  constructor(
    private readonly shell: Shell,
    private readonly pages: Pages,
    from?: KeptPages["asking"],
  ) {
    this.asks = new rust.PageAsks(from?.asks);
    this.tickets = new Map(from?.tickets);
    this.last = from?.last ?? 0;
    this.noticedAt = from?.noticedAt ?? 0;
    const asks: ConstructorParameters<typeof Picked>[2] = (page, site, file) => this.ask(page, { page: page.id, site, file, byOwner: page.byOwner() });
    this.files = new Picked(shell, pages, asks, (text) => this.notice(text), from?.files);
  }

  keep(): KeptPages["asking"] {
    return { asks: this.asks.keep(), tickets: this.tickets, last: this.last, noticedAt: this.noticedAt, files: this.files.keep() };
  }

  private get decided() {
    return (this.kept ??= new rust.SitePermissions(this.pages.folder));
  }

  guard(pages: Session) {
    this.files.guard(pages);
    pages.setPermissionCheckHandler((_contents, permission, origin, details) => {
      const { mediaType, securityOrigin } = details;
      if (HARMLESS.has(permission)) return true;
      if (permission === "fileSystem") return this.files.mayUse(rust.siteOf(origin), details as FileDetails);
      const kind = permission === "media" ? (mediaType === "video" ? "camera" : mediaType === "audio" ? "microphone" : undefined) : KINDS[permission];
      const site = rust.siteOf(securityOrigin || origin);
      return kind !== undefined && site !== null && this.decided.isAllowed(site, kind) === true;
    });
    pages.setPermissionRequestHandler((contents, permission, answer, details) => {
      const page = this.pages.pageOf(contents);
      if (HARMLESS.has(permission)) return answer(true);
      if (page === undefined) return answer(false);
      if (permission === "openExternal") {
        answer(false);
        const { externalURL = "", requestingUrl } = details as { externalURL?: string; requestingUrl: string };
        return this.program(page, externalURL, requestingUrl);
      }
      const { mediaTypes = [], securityOrigin } = details as { mediaTypes?: string[]; securityOrigin?: string };
      const kinds = permission === "media" ? mediaTypes.map((type): SitePermission => (type === "video" ? "camera" : "microphone")) : [KINDS[permission]];
      // Chromium asks for the page that is heard. Only Feresa may hear one, to play it quieter.
      if (permission === "display-capture") return answer(`${securityOrigin}/`.startsWith(`${ORIGIN}/`) && mediaTypes.every((type) => type === "audio"));
      const site = rust.siteOf(securityOrigin || details.requestingUrl);
      if (site === null || kinds.length === 0) return answer(false);
      void Promise.all(kinds.map((kind) => kind !== undefined && this.permission(page, site, kind))).then((all) => answer(all.every(Boolean)));
    });
  }

  private async permission(page: OpenPage, site: string, permission: SitePermission): Promise<boolean> {
    const known = this.decided.isAllowed(site, permission);
    if (known !== null) return known;
    return this.ask(page, { page: page.id, site, permission, byOwner: page.byOwner() });
  }

  private decide({ site, permission, file }: Ticket, allow: boolean) {
    if (file !== undefined && allow) this.files.give(site, file);
    // Every file has the same site, so an answer for one must not be kept for all.
    if (permission === undefined || !site.startsWith("http")) return;
    try {
      this.decided.set(site, permission, allow);
    } catch (error) {
      console.error(`an answer to a page was not kept: ${(error as Error).message}`);
    }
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

  private ask(page: OpenPage, wanted: Wanted): Promise<boolean> {
    return new Promise((resolve) => {
      const ticket = ++this.last;
      const { site, permission, file } = wanted;
      this.tickets.set(ticket, { site, done: resolve, ...(permission === undefined ? {} : { permission }), ...(file === undefined ? {} : { file }) });
      const ask = this.asks.add(wanted, ticket);
      if (ask !== null) {
        this.pages.toClaude(page, "The page asks for something only the owner can allow, on its tab.");
        this.shell.emit("feresa://browser/ask", ask);
      }
      this.pass();
    });
  }

  tellAgain() {
    for (const [ask] of this.asks.keep().open) this.shell.emit("feresa://browser/ask", ask);
  }

  /** The owner's own answer is on its way to who waits for it. */
  private answering = false;

  private pass() {
    for (const { ticket, allow } of this.asks.takeAnswers()) {
      const asked = this.tickets.get(ticket);
      this.tickets.delete(ticket);
      if (asked === undefined) continue;
      if (this.answering) this.decide(asked, allow);
      asked.done(allow);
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
