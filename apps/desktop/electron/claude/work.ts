import { nativeAs } from "../native";
import type { OpenPage } from "../pages/page";
import type { ClaudeWork, KeyEvent } from "./types";

interface ClaudeNative {
  /** A script: of the first number a ref may have it makes what finds and does things in a page. */
  claudeHand(): string;
  /** Down and up. Throws for a key that is not Claude's to press. */
  claudeKeys(written: string): [KeyEvent, KeyEvent];
  fileIsHere(path: string): Promise<boolean>;
  ClaudeWork: new (kept?: unknown) => ClaudeWork;
}

export const native = nativeAs<ClaudeNative>();

/** What is kept of a page from Claude's first use of it to its end. */
export class Work {
  readonly kept: ClaudeWork;
  /** A dialog that asks something gets a yes. */
  saysYes = false;
  /** The request that asked for each frame's document. */
  readonly documents: Map<string, string>;

  constructor(from?: { kept: unknown; documents: Map<string, string> }) {
    this.kept = new native.ClaudeWork(from?.kept);
    this.documents = new Map(from?.documents);
  }
}

const works = new WeakMap<OpenPage, Work>();

export const goesOnWith = (page: OpenPage, from: { kept: unknown; documents: Map<string, string> }) => void works.set(page, new Work(from));

/** Nothing for a page that Claude never used. */
export const knownOf = (page: OpenPage) => works.get(page);

export function workOf(page: OpenPage): Work {
  let work = works.get(page);
  if (work === undefined) {
    work = new Work();
    works.set(page, work);
  }
  return work;
}
