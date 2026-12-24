import { batch, createSignal } from "solid-js";
import type { Connection } from "../client/connection";
import type { SshEntry } from "../protocol/SshEntry";
import { messageOf } from "../state/app";
import { between, isWithin, parentOf, shellWord } from "./paths";

export type HostFolder = {
  /** By name, in the order they show; the last ones read while it is read again. */
  entries?: Map<string, SshEntry>;
  leftOut: number;
  /** Why the last read failed. */
  failed?: string;
};

/** A shell says its folder before each prompt, several times over while old output is drawn again. */
const SETTLE_MS = 150;

/** One terminal's host: its folders as far as they were opened, and where the command line is. */
export function createHostTree(conn: Connection, host: string) {
  const [home, setHome] = createSignal<string>();
  const [root, setRoot] = createSignal<string>();
  const [startFailed, setStartFailed] = createSignal<string>();
  const [folders, setFolders] = createSignal<Record<string, HostFolder>>({});
  const [open, setOpen] = createSignal<ReadonlySet<string>>(new Set());
  const [cwd, setCwd] = createSignal<string>();
  /** The shell waits for a command. */
  const [prompt, setPrompt] = createSignal(false);
  const [shown, show] = createSignal<string>();
  const rounds = new Map<string, number>();
  let starting: Promise<void> | undefined;
  let settling: ReturnType<typeof setTimeout> | undefined;
  let revealed: string | undefined;

  async function read(path: string) {
    const round = (rounds.get(path) ?? 0) + 1;
    rounds.set(path, round);
    let next: HostFolder;
    try {
      const folder = await conn.request("ssh.folder", { host, path });
      next = { entries: new Map(folder.entries.map((entry) => [entry.name, entry])), leftOut: folder.left_out };
    } catch (error) {
      next = { leftOut: 0, failed: messageOf(error) };
    }
    if (rounds.get(path) === round) setFolders((all) => ({ ...all, [path]: next }));
  }

  /** Reads the home folder, which the tree starts at. */
  function start(): Promise<void> {
    starting ??= conn
      .request("ssh.folder", { host })
      .then((folder) => {
        const entries = new Map(folder.entries.map((entry) => [entry.name, entry]));
        batch(() => {
          setStartFailed(undefined);
          setFolders((all) => ({ ...all, [folder.path]: { entries, leftOut: folder.left_out } }));
          setHome(folder.path);
          setRoot(folder.path);
        });
      })
      .catch((error: unknown) => {
        starting = undefined;
        setStartFailed(messageOf(error));
      });
    return starting;
  }

  function openAll(paths: string[]) {
    setOpen((now) => new Set([...now, ...paths]));
    for (const path of paths) if (folders()[path]?.entries === undefined) void read(path);
  }

  /** Opens the way to where the command line went, from the root when that is outside the tree. */
  async function follow() {
    await start();
    const [to, from] = [cwd(), root()];
    if (to === undefined || from === undefined) return;
    if (to === revealed) {
      // Whatever ran may have changed it.
      if (folders()[to]?.entries !== undefined) void read(to);
      return;
    }
    revealed = to;
    batch(() => {
      if (!isWithin(to, from)) setRoot("/");
      openAll(between(root()!, to));
    });
  }

  return {
    host,
    home,
    root,
    startFailed,
    cwd,
    prompt,
    shown,
    show,
    start,
    folder: (path: string): HostFolder | undefined => folders()[path],
    isOpen: (path: string) => open().has(path),
    toggle(path: string) {
      if (!open().has(path)) {
        setOpen((now) => new Set([...now, path]));
        void read(path);
      } else {
        setOpen((now) => new Set([...now].filter((other) => other !== path)));
      }
    },
    /** Reads one folder again, if the tree has it. */
    refresh(path: string) {
      if (folders()[path] !== undefined) void read(path);
    },
    refreshAll() {
      const top = root();
      if (top === undefined) return void start();
      for (const path of new Set([top, ...open()])) if (isWithin(path, top)) void read(path);
    },
    /** Starts the tree at another folder, with the way to the one before it open. */
    startAt(path: string) {
      const before = root();
      batch(() => {
        setRoot(path);
        openAll(before !== undefined && isWithin(before, path) ? between(path, before) : [path]);
      });
    },
    up() {
      const top = root();
      if (top !== undefined && top !== "/") this.startAt(parentOf(top));
    },
    /** What the host's shell said: `cwd=<folder>` before a prompt, `run` as a command starts. */
    heard(said: string) {
      if (said === "run") return void setPrompt(false);
      if (!said.startsWith("cwd=/")) return;
      batch(() => {
        setCwd(said.slice("cwd=".length));
        setPrompt(true);
      });
      clearTimeout(settling);
      settling = setTimeout(() => void follow(), SETTLE_MS);
    },
    /** The keys that take the command line to `path`; undefined while it would not take them as a command. */
    keysTo(path: string): string | undefined {
      const word = shellWord(path);
      // First Ctrl+E and Ctrl+U, which clear what is typed there already: bash clears only up to the cursor.
      return prompt() && word !== undefined ? `\u0005\u0015cd ${word}\r` : undefined;
    },
    dispose() {
      clearTimeout(settling);
    },
  };
}

export type HostTree = ReturnType<typeof createHostTree>;
