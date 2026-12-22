/** CSS pixels from the window's top left. */
export type Rect = { x: number; y: number; width: number; height: number };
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
  zoom: number;
  full_screen: boolean;
  /** Its process died or hangs. */
  gone: boolean;
  /** Why an update must wait for it. */
  holds?: "typed" | "playing" | "downloading" | "popup";
};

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

export type PageAsk =
  | { id: number; page: string; kind: "permission"; site: string; permission: SitePermission }
  | { id: number; page: string; kind: "program"; site: string; scheme: string };

export type Download = {
  id: string;
  page: string;
  url: string;
  path: string;
  received: number;
  total?: number;
  state: "running" | "done" | "cancelled" | "failed";
};

export type PageKey = { page: string; code: string; ctrl: boolean; shift: boolean; alt: boolean };

export interface BrowserShell {
  open(id: string, address: string, scroll?: number): Promise<void>;
  /** The page in front and its area; null hides every page. */
  place(id: string | null, area?: Rect): Promise<void>;
  holes(holes: Hole[]): Promise<void>;
  /** A JPEG data: URL of the page in front, for a dialog to dim. */
  still(id: string): Promise<string | undefined>;
  go(id: string, typed: string): Promise<void>;
  act(id: string, action: PageAction): Promise<void>;
  find(id: string, text: string, back: boolean): Promise<{ at: number; of: number }>;
  endFind(id: string): Promise<void>;
  close(id: string): Promise<void>;
  /** The address each path opens as, or null when a chat may not open it or it is not there. */
  localPages(workdir: string, paths: string[]): Promise<(string | null)[]>;
  answer(ask: number, allow: boolean): Promise<void>;
  permissions(site: string): Promise<{ permission: SitePermission; allowed: boolean }[]>;
  setPermission(site: string, permission: SitePermission, allowed: boolean | null): Promise<void>;
  downloadAct(id: string, action: "cancel" | "open" | "show"): Promise<void>;
  /** `site` null clears every site, and the second copy. */
  clearCookies(site: string | null): Promise<void>;
  /** Scroll positions, for the window an update starts; also saves the sign-ins. */
  settle(): Promise<Record<string, number>>;
  onState(handler: (state: PageState) => void): () => void;
  /** The shell makes a pop-up's id, unique across restarts; the interface makes every other page's. */
  onOpened(handler: (page: { id: string; opener: string; url: string; behind: boolean }) => void): () => void;
  onClosed(handler: (id: string) => void): () => void;
  onKey(handler: (key: PageKey) => void): () => void;
  /** A click in a page. */
  onPressed(handler: () => void): () => void;
  onAsk(handler: (ask: PageAsk) => void): () => void;
  onDownload(handler: (download: Download) => void): () => void;
  onNotice(handler: (text: string) => void): () => void;
}
