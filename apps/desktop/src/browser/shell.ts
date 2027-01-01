import type { LookedAsk } from "../protocol/LookedAsk";
import type { OwnerDeed } from "../protocol/OwnerDeed";
import type { PageFieldKind } from "../protocol/PageFieldKind";
import type { PageSpot } from "../protocol/PageSpot";
import type { PageTask } from "../protocol/PageTask";

/** CSS pixels from the window's top left. */
export type Rect = { x: number; y: number; width: number; height: number };
/**
 * `radius` rounds the page's two bottom corners, which would cover the island's own; only the left one
 * when it is `joined` to the tools at its right, and all four of a page on a phone's `screen`.
 */
export type Area = Rect & { radius: number; joined?: true; screen?: true };
export type Hole = Rect & { radius: number };

export type PageState = {
  id: string;
  url: string;
  title: string;
  /** A data: URL. */
  icon?: string;
  loading: boolean;
  can_go_back: boolean;
  can_go_forward: boolean;
  /** 1 is 100 %. */
  zoom: number;
  full_screen: boolean;
  /** Its process died or hangs. */
  gone: boolean;
  /** An error page shows instead of its address. */
  failed?: true;
  /** It makes a sound, also one that is muted. */
  audible?: true;
  /** Why an update must wait for it: not sent once its process has died, but kept while it only hangs. */
  holds?: "claude" | "typed" | "playing" | "downloading" | "popup";
};

/** Of one tab, whatever page it shows. At a `volume` of 100 it is as loud as the page itself. */
export type PageSound = { muted: boolean; volume: number };

/** How far down each page is, by its id, and those that have not handed over what they hold. */
export type Settled = { scroll: Record<string, number>; owing: string[] };

/** A JPEG in base64, and the size Claude gives its places in. */
export type PagePicture = { data: string; width: number; height: number };

export type PageAction =
  | "back"
  | "forward"
  | "reload"
  | "hard_reload"
  | "stop"
  | "devtools"
  | "zoom_in"
  | "zoom_out"
  | "zoom_reset";

export type SitePermission = "camera" | "microphone" | "location" | "notifications" | "clipboard";

/** `site` is an origin (`https://example.com`), here and in every call below. */
export type PageAsk =
  | { id: number; page: string; kind: "permission"; site: string; permission: SitePermission }
  | { id: number; page: string; kind: "program"; site: string; scheme: string }
  | { id: number; page: string; kind: "file"; site: string; path: string; folder: boolean; writes: boolean };

/** `native` for one that keeps its opener, in a view of its own. */
export type OpenedPage = { id: string; opener: string; url: string; behind: boolean; native?: true };

export type Download = {
  id: string;
  page: string;
  url: string;
  path: string;
  received: number;
  total?: number;
  /** Bytes a second, only while it runs. */
  speed?: number;
  state: "running" | "paused" | "done" | "cancelled" | "failed";
  /** It can go on after a restart. */
  resumes?: true;
};

/** How much the shell tells of a page: only what went wrong, or everything the developer tools show. */
export type ToolLevel = "off" | "errors" | "all";
/** An event of the DevTools protocol, or `console.again` before every message is told once more. */
export type ToolEvent = { page: string; event: string; told: unknown };
/** A phone's or a tablet's, in CSS pixels, with `density` of its own to each. */
export type Screen = { width: number; height: number; density: number };

/** The size a phone sees a page at, and the pixels of its picture to each of those. */
export type LiveView = { width: number; height: number; scale: number };
/**
 * How much larger than that size the page is drawn in its element, and how much smaller that shows in the window.
 * `pixels` are those of its picture to each of the size's, where they are not as many as the phone asked for.
 */
export type LiveDrawn = { scale: number; shrinks: number; pixels?: number };
/** What a picture does not say of the page. `pointer` is where Claude points. */
export type LiveTold = { id: string; field?: PageFieldKind; pointer?: PageSpot; ask?: LookedAsk };
/** What the owner does with their finger and keys on the phone. */
export type OwnerTouch = Extract<OwnerDeed, { deed: "tap" | "scroll" | "type" | "press" | "answer" }>;

/** How many of Chrome's cookies are in the browser now, and how many are not. */
export type Copied = { came: number; missed: number };

export type PageKey = { page: string; code: string; ctrl: boolean; shift: boolean; alt: boolean };

/** After an update the open pages can stay in the window from before it, which then lies over this one. */
export interface PagesElsewhere {
  /** Whether they do now. */
  are(): boolean;
  /** Whether an update may leave them in this window. */
  mayStay(): boolean;
  /** When the update came. */
  since: number;
  /** Ends that window. The pages open here anew, each with what `settle` kept of it. */
  comeHome(): Promise<void>;
  /** They are in this window from now on, and none of them is open yet. */
  onHome(handler: () => void): () => void;
}

export interface BrowserShell {
  elsewhere?: PagesElsewhere;
  /** Whose own developer tools the action `devtools` opens. */
  engine: "Edge" | "Chromium";
  /** Pages are drawn as part of the interface, which can lie over them: they need no holes and no picture. */
  inDocument?: true;
  /** For a remembered or a linked address. */
  open(id: string, address: string, scroll?: number): Promise<void>;
  /**
   * The page in front and its area; null hides every page. Without an area it takes the last one
   * given, and nothing shows if there was none.
   */
  place(id: string | null, area?: Area): Promise<void>;
  /** Gives the keyboard to that page, or on null to the interface: a page is its own native window, which DOM focus cannot take it from. */
  focus(id: string | null): Promise<void>;
  holes(holes: Hole[]): Promise<void>;
  /** A JPEG data: URL of the page in front, for a dialog to dim. */
  still(id: string): Promise<string | undefined>;
  /** For what the owner typed or picked; makes the page if it is not open yet. */
  go(id: string, typed: string): Promise<void>;
  act(id: string, action: PageAction): Promise<void>;
  /** Makes the page if it is not open yet, and lasts until it is changed or the page closes. */
  sound(id: string, sound: PageSound): Promise<void>;
  /** `at` counts from 1, and is 0 when nothing matches. */
  find(id: string, text: string, back: boolean): Promise<{ at: number; of: number }>;
  endFind(id: string): Promise<void>;
  close(id: string): Promise<void>;
  /** The address each path opens as, or null when a chat may not open it or it is not there. */
  localPages(workdir: string, paths: string[]): Promise<(string | null)[]>;
  /** Does nothing for an ask that has ended. */
  answer(ask: number, allow: boolean): Promise<void>;
  permissions(site: string): Promise<{ permission: SitePermission; allowed: boolean }[]>;
  setPermission(site: string, permission: SitePermission, allowed: boolean | null): Promise<void>;
  /** Null for the owner's own pages, where ads are never blocked. */
  blocksAds(site: string): Promise<boolean | null>;
  /** For what its pages load from then on. */
  setBlocksAds(site: string, on: boolean): Promise<void>;
  /** The running and unfinished ones, also from before a restart. Does not start the browser. */
  downloads(): Promise<Download[]>;
  downloadAct(id: string, action: "pause" | "resume" | "cancel" | "open" | "show"): Promise<void>;
  /** Those that ended can no longer be opened or shown by their ids. Their files stay. */
  forgetDownloads(): Promise<void>;
  /**
   * Every cookie the site could be sent, at any path, parent domains included. `site` null clears
   * every site, and the second copy.
   */
  clearCookies(site: string | null): Promise<void>;
  /** Makes Feresa's extension for Chrome ready and gives its folder, for the owner to load there. */
  fromChrome(): Promise<string>;
  /** Keeps what the pages of these tabs hold for the window an update starts; also saves the sign-ins. */
  settle(tabs: string[]): Promise<Settled>;
  /** The address of what Claude wants to open; refused when a chat may not open it. */
  address(workdir: string, written: string): Promise<string>;
  /** Does one thing for Claude in an open page, which stays live from then on, in view or not. */
  use(id: string, task: PageTask): Promise<{ text: string; picture?: PagePicture }>;
  /** Claude has finished with the page. */
  rest(id: string): Promise<void>;
  /** Sends pictures of this one page while Claude uses it, a few a second. */
  picture(id: string | null): Promise<void>;
  /** Lasts until it is changed, through every page the tab shows. */
  tools(id: string, level: ToolLevel): Promise<void>;
  /** Asks the page by the DevTools protocol. Only what the tools need gets through. */
  tool(id: string, method: string, params: Record<string, unknown>): Promise<unknown>;
  /** Shows the page as on this screen, drawn as large as its area; null is the window's own. */
  screen(id: string, screen: Screen | null): Promise<void>;
  /**
   * Lays the page out for a phone and sends pictures of it, in view or not; null gives it back the size it had. After
   * each picture the next waits for `liveSeen`.
   */
  live(id: string, view: LiveView | null): Promise<void>;
  liveSeen(id: string): Promise<void>;
  /** Only in a page that is `live`. */
  touch(id: string, touch: OwnerTouch): Promise<void>;
  /** The web address of what was typed, or of the search for it; refused when it is of a file. */
  webAddress(typed: string): Promise<string>;
  onLive(handler: (picture: PagePicture & { id: string }) => void): () => void;
  onLiveTold(handler: (told: LiveTold) => void): () => void;
  /** An update ended them all, and they are to be asked for again. */
  onLiveOver(handler: () => void): () => void;
  onTool(handler: (event: ToolEvent) => void): () => void;
  onState(handler: (state: PageState) => void): () => void;
  /** The shell makes a pop-up's id, unique across restarts; the interface makes every other page's. */
  onOpened(handler: (page: OpenedPage) => void): () => void;
  /** Only for a page that closes itself, not after `close`. */
  onClosed(handler: (id: string) => void): () => void;
  /** Chromium's sound process ended by itself, and with it whatever a page below full volume is heard through. */
  onSoundLost(handler: () => void): () => void;
  onKey(handler: (key: PageKey) => void): () => void;
  /** A click in a page. */
  onPressed(handler: () => void): () => void;
  onAsk(handler: (ask: PageAsk) => void): () => void;
  /** An ask that ended without an answer: its page went elsewhere or closed. */
  onAskGone(handler: (ask: number) => void): () => void;
  onDownload(handler: (download: Download) => void): () => void;
  onNotice(handler: (text: string) => void): () => void;
  /** Cookies came from Chrome. It waits until the owner is back in Feresa. */
  onCopied(handler: (copied: Copied) => void): () => void;
  /** `data` is a JPEG in base64. */
  onPicture(handler: (picture: { id: string; data: string }) => void): () => void;
}
