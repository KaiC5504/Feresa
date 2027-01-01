import type { Input } from "electron";
import type { SitePermission } from "../../src/browser/shell";
import type { AskedFile } from "../kept";
import { nativeAs } from "../native";
import type { Special } from "./hiding";

/** The files the local page in one tab was made from. */
export interface PageFiles {
  /** Whether the page may read the file, which is then watched. */
  mayRead(address: string, servers: string[]): Promise<boolean>;
  leave(): void;
  arrive(): void;
  stay(): void;
  readonly isEmpty: boolean;
  /** Whether one changed and stood still between two looks. */
  haveChanged(): Promise<boolean>;
  /** The page is about to show them. False when it did already. */
  takeChanges(): boolean;
  /** For the next one of the page. */
  keep(): unknown;
}

/** The ways a page and its frames went, for the downloads that come of them. */
export interface PageTrips {
  newDocument(): void;
  hasGuest(): void;
  went(id: number, address: string, posted: boolean, isFrames: boolean, shown: string): void;
  sender(shown: string): string | null;
  wayTo(address: string): { addresses: string[]; isTop: boolean };
  keep(): unknown;
}

export interface SiteZooms {
  of(address: string): number;
  step(address: string, larger: boolean): void;
  reset(address: string): void;
  save(): void;
}

export interface SitePermissions {
  /** Throws for what is not a site. */
  of(site: string): { permission: SitePermission; allowed: boolean }[];
  isAllowed(site: string, permission: SitePermission): boolean | null;
  set(site: string, permission: SitePermission, allowed: boolean | null): void;
}

export interface AdBlock {
  /** Nothing is blocked before it has ended. */
  load(): Promise<void>;
  /** The lists to fetch again. */
  due(): [name: string, address: string][];
  /** False for what is not that list. `load` then reads what was kept. */
  keep(name: string, text: string): Promise<boolean>;
  /** Null where none are ever blocked. */
  isOn(page: string): boolean | null;
  set(page: string, on: boolean): void;
  /** `page` is what the tab shows, `from` the document in it that asks. */
  blocks(address: string, page: string, from: string, kind: string): boolean;
  /** The CSS that hides ads in the document at `address`. */
  style(address: string, page: string): string | null;
  /** For the document at `address`, before its own scripts run. */
  script(address: string, page: string): string | null;
  special(address: string, page: string): Special[];
}

export type Wanted = { page: string; site: string; permission?: SitePermission; scheme?: string; file?: AskedFile; byOwner: boolean };

/** Every ticket is answered in `takeAnswers`, at once when the owner is not to be asked. */
export interface PageAsks {
  add(wanted: Wanted, ticket: number): { id: number } | null;
  answer(id: number, allow: boolean): void;
  end(page: string): number[];
  takeAnswers(): { ticket: number; allow: boolean }[];
  /** `open` has each ask with the tickets that wait for it. */
  keep(): { open: [ask: { id: number }, tickets: number[]][] };
}

interface PagesNative {
  addressTold(url: string): string;
  addressOfPage(written: string): string | null;
  addressName(url: string): string;
  showsInAWindow(url: string): boolean;
  maySave(page: string, concerned: string[]): boolean;
  siteOf(address: string): string | null;
  /** Throws for a program that a page may not start. */
  outsideProgram(address: string): { scheme: string; address: string };
  isFeresasKey(code: string, ctrl: boolean, shift: boolean, alt: boolean): boolean;
  isSameSite(one: string, other: string): boolean;
  areOneSite(one: string, other: string): boolean;
  staysHere(url: string): Promise<boolean>;
  watchScript(): string;
  PageFiles: new (kept?: unknown) => PageFiles;
  PageTrips: new (kept?: unknown) => PageTrips;
  SiteZooms: new (folder: string) => SiteZooms;
  SitePermissions: new (folder: string) => SitePermissions;
  PageAsks: new (kept?: unknown) => PageAsks;
  AdBlock: new (folder: string) => AdBlock;
}

export const rust = nativeAs<PagesNative>();

/** Whether Feresa has the key, wherever the keyboard is. */
export const isFeresas = ({ code, control, shift, alt }: Input) => rust.isFeresasKey(code, control, shift, alt) || ((code === "F11" || code === "F12") && !control && !shift && !alt);
