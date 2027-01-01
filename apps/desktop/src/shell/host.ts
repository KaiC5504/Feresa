import type { BrowserShell } from "../browser/shell";
import type { ScreenShell } from "../screen/shell";
import type { AppsShell } from "../apps/shell";
import type { SimulatorShell } from "../simulator/shell";
import type { WindowControls } from "./window";
import { createElectronHost, electronShell } from "./electronHost";

/** A Windows notification about one chat; `kind` is the alert's. */
export interface Notification {
  title: string;
  body: string;
  thread_id: string;
  kind: string;
  item_id?: string;
}

/** What the owner did with a notification: clicked its body, or one of its buttons. */
export interface ToastAction {
  thread_id: string;
  item_id?: string;
  action: "open" | "allow" | "deny";
}

/** The parts of the shell that outlive the window, notifications and Quit from the tray, and its place in front. */
export interface AppShell {
  notify(n: Notification): Promise<void>;
  exit(): Promise<void>;
  /** After Windows has asked the owner for permission, which can leave another window in front. */
  toFront(): Promise<void>;
  onToast(handler: (action: ToastAction) => void): () => void;
  onQuit(handler: () => void): () => void;
}

/** A build staged by tools/update.ps1 that differs from the running one. */
export interface UpdateReady {
  app_version: string;
  built_ms: number;
  /** The core restarts too: its program or its protocol changed. */
  with_core: boolean;
  /** The core changes without stopping anything: the running one hands its agents and terminals to the next. */
  seamless: boolean;
  /** The helper's program changes too; a running helper carries on from the old one. */
  helper_changed: boolean;
  /** Only the interface differs in the window, which then takes it in as it is, its web pages untouched. */
  in_place?: boolean;
  /** The next core warms up beside the running one and takes over in one step, so nobody notices it. */
  no_gap?: boolean;
  /** This window is the staged one already, interface and all. */
  same_window?: boolean;
  /** Its window can come while the web pages stay in this one. */
  leaves_pages?: boolean;
  /** The device that sent it. Such a build puts itself in once nothing runs, a new core too. */
  sent_from?: string;
}

/** Where the core listens. */
export interface CoreEndpoint {
  port: number;
  token: string;
  /** The core an update put in failed to start, so the one from before it is running again. */
  rolled_back?: boolean;
}

/** A core that waits beside the running one for its turn. */
export interface NextCore {
  pid: number;
  port: number;
  token: string;
}

/** Swapping in a staged build: the programs first, then a new window in place of this one. */
export interface UpdateShell {
  updateStatus(): Promise<UpdateReady | null>;
  onUpdateReady(handler: (ready: UpdateReady | null) => void): () => void;
  /** "Update Feresa" in the tray menu. */
  onUpdateAsked(handler: () => void): () => void;
  /**
   * Refused when the staged build would do more than was offered, such as restart a core that was to hand over.
   * Answers whether the build put in is seamless, which it may be where a restart was offered.
   */
  swapUpdate(offered: Pick<UpdateReady, "with_core" | "seamless" | "in_place">): Promise<boolean>;
  /** Starts the core that was swapped in and lets it warm up. Refused when it cannot take over from the running one. */
  nextCore(): Promise<NextCore>;
  /** The update was only a core, which runs now. */
  coreChanged(): Promise<void>;
  undoUpdate(): Promise<void>;
  /**
   * Starts the new window and exits this one. Taking over, the new window paints while this one
   * stays up and shows in its place before it goes; otherwise it starts once this one has gone.
   * With `pagesStay` this window goes on for its web pages, over the new one, once the interface here has ended.
   */
  relaunch(takeOver: boolean, pagesStay?: boolean): Promise<void>;
  /**
   * Puts the new interface in place of this one, in this window. `handOver` comes last before this one goes, and calls
   * it off by throwing. One that does not start gives way to this one again.
   */
  swapInterface(withCore: boolean, handOver: () => Promise<void>): Promise<void>;
  /** This window has reached its core, so the programs an update replaced can go. */
  updateSettled(): Promise<void>;
  /** The page shows its content, not a loading state: when a window taking over shows. */
  pageReady(): Promise<void>;
}

/** Files dragged in from outside the window, at a point on the page in CSS pixels. */
export type FileDrag =
  | { type: "over"; x: number; y: number }
  | { type: "drop"; x: number; y: number; paths: string[] }
  | { type: "leave" };

/** A dropped image as the shell read it, or why it did not. */
export type DroppedImage =
  | { kind: "image"; media_type: string; data_base64: string }
  | { kind: "too_large" }
  | { kind: "unsupported" };

/** A dropped file or folder as the shell found it; `preview` is an SVG or BMP small enough to draw. */
export type DroppedFile =
  | { kind: "folder" }
  | { kind: "file"; preview?: { media_type: string; data_base64: string } };

/** The shell takes drops from Explorer itself, so the page gets their paths, not files. */
export interface FileDrops {
  onFileDrag(handler: (drag: FileDrag) => void): () => void;
  /** Refused for a path that did not come from a drop just now, and once read, for that drop. */
  readDroppedImage(path: string, maxBytes: number): Promise<DroppedImage>;
  /** Refused as `readDroppedImage` is; each drop of a path is read once, by one or the other. */
  describeDropped(path: string): Promise<DroppedFile>;
}

export type PickKind = "files" | "folder";
export type PlaceKind = "home" | "desktop" | "documents" | "downloads" | "screenshots";

export interface DiskEntry {
  name: string;
  path: string;
  folder: boolean;
  repository: boolean;
  modified_ms?: number;
  size?: number;
  /** `false` for a folder that can only be opened. */
  pickable?: boolean;
}

export interface DiskListing {
  path: string;
  entries: DiskEntry[];
  /** The file a typed path named, when it named a file and not a folder. */
  file?: string;
}

export interface OpenedPicker {
  id: number;
  places: { kind: PlaceKind; path: string }[];
  drives: string[];
}

/** The shell reads the disk for the page's picker, and takes only what it listed for it. */
export interface PickerShell {
  /** Closes any picker opened before. */
  openPicker(kind: PickKind): Promise<OpenedPicker>;
  listFolder(id: number, path: string): Promise<DiskListing>;
  /** Refused for a path the picker did not list; picked files are read as a drop is. */
  finishPicker(id: number, paths: string[]): Promise<void>;
  closePicker(id: number): Promise<void>;
}

/** What the page may ask of whatever window it runs in. */
export interface Host extends AppShell, UpdateShell, FileDrops, PickerShell {
  window: WindowControls;
  browser: BrowserShell;
  simulators: SimulatorShell;
  apps: AppsShell;
  screens: ScreenShell;
  coreEndpoint(): Promise<CoreEndpoint>;
  /** An update brought the interface that asks. One from before it can load again while the update is under way. */
  broughtByUpdate(): Promise<boolean>;
  openExternal(url: string): Promise<void>;
  /** Zooms the interface, and leaves the web pages in it at their own zoom. */
  zoom(factor: number): Promise<void>;
  /** Windows' "Hide pointer while typing" mouse setting. */
  hidesPointerWhileTyping(): Promise<boolean>;
  /** Stops hearing from the shell. */
  close(): void;
}

let host: Host | undefined;

/** The host of the app the page runs in, undefined in a plain browser. */
export function detectHost(): Host | undefined {
  if (host !== undefined) return host;
  const electron = electronShell();
  if (electron !== undefined) host = createElectronHost(electron);
  return host;
}

/** For the end of this interface: the next may be of the same script. */
export function closeHost() {
  host?.close();
  host = undefined;
}
