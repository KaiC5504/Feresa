import type { ChildProcessByStdio } from "node:child_process";
import type { Duplex, Readable, Writable } from "node:stream";
import type { BrowserWindow, DownloadItem, Rectangle, Referrer, Tray, View, WebContents, WebContentsView } from "electron";
import type { Stopped } from "./pages/media";
import type { Watched } from "./pages/watch";

// What the window's program hands to the one an update puts in its place, and how the starter, which stays, deals with
// both. A build in which this file is another replaces the window (`tools/electron/pack.mjs`), so nothing here needs a
// version. Whatever is no plain value is the browser's own, or ends what the program before began.

// It names no shape of a file that may change without that. What the interface has too is written out again, so that a
// change to it there does not compile until this file follows.
type Rect = { x: number; y: number; width: number; height: number };
type Area = Rect & { radius: number; joined?: true; screen?: true };
type Hole = Rect & { radius: number };
type Screen = { width: number; height: number; density: number };
type ToolLevel = "off" | "errors" | "all";
type SitePermission = "camera" | "microphone" | "location" | "notifications" | "clipboard";
type PageBox = {
  id: number;
  kind: "alert" | "confirm" | "prompt" | "leave" | "sign_in" | "failed";
  title: string;
  text: string;
  yes: string;
  no?: string;
  value?: string;
};
type Download = {
  id: string;
  page: string;
  url: string;
  path: string;
  received: number;
  total?: number;
  speed?: number;
  state: "running" | "paused" | "done" | "cancelled" | "failed";
  resumes?: true;
};
/** What the owner put into a field of a page: text, a tick, or the ones picked of a list. */
export type Field = { path: [selector: string, at: number][]; value?: string; checked?: boolean; picked?: string[] };

export type Program = {
  dev: boolean;
  name: string;
  appId: string;
  data: string;
  backups: string;
  downloads: string;
};

export type Told = { event: string; payload: unknown };

export interface Starter {
  /** The window's own files, which stay with it. */
  readonly folder: string;
  heard(told: Told): void;
  /** To the interface, from a program that is not in place any more. */
  emit(event: string, payload: unknown): void;
  /** Puts the program in `folder` in place, if it is another. When it throws, the one from before goes on. */
  swap(folder: string): Promise<void>;
  goBack(): void;
  /** Throws when the new program has failed since. */
  stays(): Promise<void>;
}

export interface Code {
  program(): Program;
  start(starter: Starter, kept?: Kept): Running;
}

export interface Running {
  command(event: Electron.IpcMainInvokeEvent, name: string, args: unknown): Promise<unknown>;
  dropped(event: Electron.IpcMainInvokeEvent, paths: string[]): void;
  serve(request: Request): Promise<Response>;
  hears(told: Told): void;
  emit(event: string, payload: unknown): void;
  /** Whether nothing is half done that another program could not go on with. */
  isSettled(): boolean;
  keep(): Kept;
  /** What it was asked is still answered. */
  end(): void;
}

/** The native module of a program that ended, which still answers and may still download. */
export type Old = { native: { close(): void }; isBusy(): boolean };

export type Kept = {
  /** The program that takes this over is the one from before an update that failed. */
  isBack?: true;
  shell: KeptShell;
  updates: KeptUpdates;
  tray: { tray: Tray | undefined; isUpdateReady: boolean };
  /** None while the web pages are in the window from before an update. */
  browser: KeptBrowser | undefined;
  elsewhere: KeptElsewhere | undefined;
  simulators: KeptSimulators;
  apps: KeptApps;
  olds: Old[];
};

export type KeptBrowser = {
  signIns: KeptSignIns;
  copied: { came: number; missed: number } | undefined;
  pages: KeptPages;
  tools: KeptTools;
  claude: KeptClaude;
};

/** `socket` goes to the program that has the pages, and `shows` is what it shows of them. */
export type KeptElsewhere = { since: number; socket: Duplex; pid: number; shows: { id: string | null; area?: Area; holes: Hole[] } };

export type Held = { told: [string, unknown][]; over: Promise<void>; end(): void };
export type KeptShell = { window: BrowserWindow | undefined; held: Held | undefined };

export type KeptUpdates = {
  interfaces: string[];
  wentBack: boolean;
  withCore: boolean;
  /** Tells whoever swapped the programs how it ended. */
  stayed(shows: boolean): Promise<void>;
};

export type KeptSignIns = { hasProfile: boolean; isBack: boolean; keeper: WebContentsView | undefined; usedAt: number; saidSignInAgain: boolean };

/** What a page is, without what drives it. */
export interface PagePlain {
  claude: boolean;
  work: { turn: number; nextRef: number; pictureScale?: number };
  servers: Set<string>;
  isPopup: boolean;
  asked: string | undefined;
  leftBlank: boolean;
  scrollDown: number | undefined;
  fields: Field[] | undefined;
  fieldsOf: string | undefined;
  owesSince: number | undefined;
  filled: (() => void) | undefined;
  comesBack: string | undefined;
  downloading: boolean;
  gone: boolean;
  hung: boolean;
  inFront: boolean;
  asleep: boolean;
  frozenAt: number;
  pausedPlayers: Stopped[];
  lostSound: boolean;
  silent: boolean;
  hiddenSince: number;
  leaves: boolean;
  asksToLeave: boolean;
  wentLast: (() => void) | undefined;
  untrusted: string | undefined;
  press: { button: string; ctrl: boolean; shift: boolean; at: number } | undefined;
  keyAt: number;
  claudeAt: number;
  failed: boolean;
  prints: boolean;
  fullScreen: boolean;
  hasShown: boolean;
  icon: string | undefined;
  iconOnWay: string | undefined;
  watched: Watched;
  told: string;
  toldAt: number;
}

export type Matches = { at: number; of: number };
export type KeptPage = {
  id: string;
  contents: WebContents;
  opener: string | undefined;
  plain: PagePlain;
  /** Of the native module. */
  files: unknown;
  trips: unknown;
  /** The sessions of its frames that run in processes of their own. */
  frames: string[];
  search: { text: string; found: Matches } | undefined;
  /** What a local page keeps for its tab. */
  stored: Map<string, string> | undefined;
};

/** Who waits for the answer to a box. */
export type BoxFrom =
  | { kind: "login"; answer(user?: string, password?: string): void }
  | { kind: "dialog"; answer(accept: boolean, text: string): void }
  | { kind: "leave"; again: (() => void) | undefined }
  /** `refused`: the certificate that was not trusted. */
  | { kind: "failed"; refused: string | undefined };

/** A file or folder a page wants to read, or to change. */
export type AskedFile = { path: string; folder: boolean; writes: boolean };
export type Ticket = { site: string; permission?: SitePermission; file?: AskedFile; done(allow: boolean): void };
/** What a site may read and change, by its path in small letters. */
export type GivenFiles = Map<string, Map<string, { folder: boolean; writes: boolean }>>;

export type KeptPages = {
  started: boolean;
  front: string | undefined;
  pages: KeptPage[];
  /** What the pages of the window before held, as far as it was read; the file has those of this one too. */
  carried: Map<string, CarriedPage> | undefined;
  stored: { all: Map<string, string> | undefined; isUnsaved: boolean };
  asking: { asks: unknown; tickets: Map<number, Ticket>; last: number; noticedAt: number; files: GivenFiles };
  boxes: { last: number; open: { page: string; box: PageBox; from: BoxFrom }[]; trusted: Set<string> };
  popups: {
    coming: [string, { opener: string; url: string; from: Referrer | undefined }][];
    views: { page: string; clip: View; view: WebContentsView }[];
    live: Set<string>;
    front: { id: string; area: Area; free: Rect } | undefined;
  };
  downloads: { items: Map<string, DownloadItem>; rust: DownloadsNative; isOpen: boolean };
};

export type CarriedPage = {
  /** As the interface knows the address. */
  url: string;
  entries: Electron.NavigationEntry[];
  index: number;
  fields: Field[];
  /** The tab's own storage of the site it shows. */
  session?: { origin: string; items: [string, string][] };
};

export type DownloadState = "running" | "paused" | "finished" | "cancelled" | "stopped";

/** Downloads end in the native module they began in. */
export interface DownloadsNative {
  /** Only the first call counts. */
  downloadsOpen(folder: string, userAgent: string): void;
  /** Null when the owner was told already why not. Throws for a page that may start no more. */
  downloadStart(starting: {
    page: string;
    host: string;
    url: string;
    addresses: string[];
    from: string | null;
    isTop: boolean;
    total: number;
    name: string;
  }): { id: string; file: string } | null;
  downloadTold(id: string, progress: { received: number; total: number; canResume: boolean; state: DownloadState }): void;
  downloadCookies(ask: number, all: { cookies: object[] }): void;
  downloadHolds(page: string): boolean;
  downloadsList(): Promise<Download[]>;
  downloadAct(id: string, action: "pause" | "resume" | "cancel"): Promise<void>;
  downloadFile(id: string): Promise<string>;
  downloadsForget(): Promise<void>;
  downloadsRest(within: number): Promise<void>;
  /** Whether one is under way that only this module can bring to its end. */
  downloadsAtWork(): boolean;
  /** For good, with the list on the disk. */
  downloadsEnd(): void;
}

export type KeptTools = {
  of: { page: string; level: ToolLevel; screen?: Screen; area?: Rectangle; drawn?: { screen: Screen; scale: number }; picks: boolean }[];
  /** The phone's page that is in front, and the one the owner's mouse is over. */
  front: string | undefined;
  over: string | undefined;
};

export type KeptClaude = { pictured: string | undefined; works: { page: string; kept: unknown; documents: Map<string, string> }[] };

export type Ssh = ChildProcessByStdio<Writable, Readable, Readable>;
export type Simulating = {
  ssh: Ssh;
  tries: number;
  /** Its program on the Mac has this in its name. */
  token: string;
  begun: boolean;
  resting: boolean;
  /** When one out of view is to end. */
  restsUntil: number | undefined;
  /** Its tab is closed, and only a command that still uses it keeps it. */
  leaving: boolean;
  /** The end of what ssh complained of. */
  said: string;
  /** What came and is not read yet. */
  rest: Buffer;
  words: string;
};
export type KeptAppWindow = {
  window: number;
  pid: number;
  app: "godot";
  session: string;
  title: string;
  program: string;
  /** The run of Feresa's that it comes from. */
  run: number | undefined;
  command: { thread: string; what: string } | undefined;
};
export type KeptApps = {
  programs: { thread_id: string; session_id: string; app: "godot"; pid: number; program: string; what: string }[];
  runs: { number: number; session: string; app: "godot"; child: ChildProcessByStdio<null, Readable, Readable>; said: string; tail: string }[];
  windows: KeptAppWindow[];
  shown: { id: string; area: Rect & { radius: number }; holes: Hole[] } | undefined;
  lastRun: number;
};
export type KeptSimulators = {
  running: Map<string, Simulating>;
  front: string | undefined;
  claudes: Set<string>;
  /** Those Claude has finished with, and when each is to be shut down. */
  finished: Map<string, number>;
  commandsUse: Map<number, Set<string>>;
  watched: Map<number, Set<string>>;
  watch: { ssh: Ssh; rest: string } | undefined;
  isFollowed: boolean;
};
