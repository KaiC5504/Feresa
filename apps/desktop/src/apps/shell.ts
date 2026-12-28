import type { AppKind } from "../protocol/AppKind";
import type { AppProgram } from "../protocol/AppProgram";
import type { Hole, Rect } from "../browser/shell";

export type AppWindow = {
  id: string;
  app: AppKind;
  session: string;
  title: string;
  program: string;
  /** The chat's command that runs it, when Feresa did not start it. */
  command?: { thread: string; what: string };
  /** It does not answer, and is kept out of the tab meanwhile. */
  hangs?: boolean;
};

export type AppProject = { folder: string; name: string };

export type AppStart = {
  session: string;
  app: AppKind;
  program: string;
  folder: string;
  editor: boolean;
  args: string[];
  size: { width: number; height: number };
};

export type AppEnd = { session: string; run: number; code: number | null; said: string };

/** Places are in the window's own pixels. */
export type AppAct =
  | { do: "press"; x: number; y: number; right?: boolean; twice?: boolean; ms?: number }
  | { do: "drag"; x: number; y: number; to_x: number; to_y: number; ms?: number }
  | { do: "hover"; x: number; y: number }
  | { do: "scroll"; x: number; y: number; notches: number }
  | { do: "type"; text: string }
  | { do: "key"; key: number; ctrl?: boolean; shift?: boolean; alt?: boolean; ms?: number };

export type AppPicture = { src: string; width: number; height: number; full: { width: number; height: number } };

/** Other apps' own windows, laid over a tab. */
export interface AppsShell {
  /** The apps that the chats' commands run now. */
  follow(programs: AppProgram[]): Promise<void>;
  projects(app: AppKind, folder: string): Promise<AppProject[]>;
  /** Whether the program is still where it was. */
  exists(program: string): Promise<boolean>;
  /** Answers with a number that its end is told by. */
  start(start: AppStart): Promise<number>;
  /**
   * Lays the window there, or takes the one in view out of it. In the screen's pixels, from the corner of Feresa's window.
   * Answers whether the one it takes out had the keyboard, which Feresa's window has from then on.
   */
  show(id: string | null, area?: Rect & { radius: number }, holes?: Hole[]): Promise<boolean>;
  /** Hands it the keyboard. */
  focus(id: string): Promise<void>;
  /** As it is now, at most `longest` pixels long. */
  look(id: string, longest: number): Promise<AppPicture>;
  act(id: string, act: AppAct): Promise<void>;
  /** What the session's own runs have printed since this was last asked. */
  said(session: string): Promise<string>;
  /** Asks it to close, which it may answer with a question of its own. */
  close(id: string): Promise<void>;
  /** Ends its program at once. */
  stop(id: string): Promise<void>;
  /** Closes what Feresa started for the session, without waiting for an answer; what a command runs goes on out of sight. */
  leave(session: string): Promise<void>;
  onWindows(handler: (windows: AppWindow[]) => void): () => void;
  onEnded(handler: (end: AppEnd) => void): () => void;
}
