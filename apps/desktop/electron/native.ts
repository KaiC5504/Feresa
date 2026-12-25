import { createRequire } from "node:module";
import { join } from "node:path";
import type { CoreEndpoint, DiskListing, DroppedFile, DroppedImage, OpenedPicker } from "../src/shell/host";

const module = createRequire(__filename)(join(__dirname, "feresa-shell.node")) as unknown;

/** The Rust half of the shell (`crates/shell-node`), as the functions that `T` names. */
export const nativeAs = <T>() => module as T;

export type Program = {
  dev: boolean;
  name: string;
  appId: string;
  data: string;
  backups: string;
  downloads: string;
};

export interface Native {
  /** In place of who listened before. */
  listen(heard: (told: { event: string; payload: unknown }) => void): void;
  /** Ends what goes on by itself until this module is used again. */
  rest(): void;
  /** For good, once nothing waits for an answer of this module. */
  close(): void;
  program(): Program;
  coreEndpoint(coreExe: string, afterUpdate: boolean): Promise<CoreEndpoint>;
  hidesPointerWhileTyping(): boolean;
  endWithin(atMostMs: number): void;
  /** What was typed in the address box: a file, a site, or a search for the words. */
  addressTyped(typed: string): Promise<string>;
  /** Null for what is not a page's address, or a file that is not here. */
  addressWritten(workdir: string, written: string): Promise<string | null>;
  /** False for a file that is no web page. */
  addressIsForClaude(url: string): boolean;
  localPages(workdir: string, paths: string[]): Promise<(string | null)[]>;
  /** Throws for a link that may not leave Feresa. */
  outsideLink(url: string): string;
  pickerOpen(kind: string): Promise<OpenedPicker>;
  pickerList(id: number, path: string): Promise<DiskListing>;
  pickerFinish(id: number, paths: string[]): void;
  pickerClose(id: number): void;
  /** Files dropped on the window: the page may read each of them once. */
  dropped(paths: string[]): void;
  describeDropped(path: string): Promise<DroppedFile>;
  readDroppedImage(path: string, maxBytes: number): Promise<DroppedImage>;
}

export const native = nativeAs<Native>();
