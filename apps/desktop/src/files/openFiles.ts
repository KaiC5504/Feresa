import { type Accessor, batch, createEffect, createSignal, onCleanup } from "solid-js";
import { type Connection, NotConnected, RpcFailure } from "../client/connection";
import type { FileRead } from "../protocol/FileRead";
import { onKeepNow } from "../shell/carry";
import { type AppState, messageOf } from "../state/app";
import { dropDraft, keepDraft, keptDrafts } from "./drafts";

export type Shown =
  | { state: "loading" }
  | { state: "failed"; message: string }
  | { state: "gone" }
  | { state: "text" }
  | { state: "image"; src: string }
  | { state: "other" }
  | { state: "too_big"; bytes: number };

/** The file as last read or saved; no version for one that is not on disk. */
type Base = { text: string; version?: string };
/** What the file became while there were unsaved edits; no text once it is gone, or text no more. */
export type Theirs = { text?: string; version?: string };

/** Puts each text in the editor in turn, each a step to undo when `undoable`. */
type Replace = (texts: string[], undoable: boolean) => void;

type Wanted = { line: number } | { heading: string };

export interface OpenFile {
  readonly sessionId: string;
  readonly path: string;
  shown: Accessor<Shown>;
  base: Accessor<Base>;
  dirty: Accessor<boolean>;
  theirs: Accessor<Theirs | undefined>;
  /** Why the last save did not go. */
  problem: Accessor<string | undefined>;
  /** The line of its text or the heading of its preview to bring into view, new with each time it is asked for. */
  wanted: Accessor<Wanted | undefined>;
  text(): string;
  /** Whether it shows as it reads, not as text to edit; undefined until its tab first shows. */
  preview: Accessor<boolean | undefined>;
  showPreview(on: boolean): void;
  /** What was on top of the preview when it went away: which block of which piece, and how far above it the view began. */
  readTo?: { piece: number; block: number; above: number };
  /** From the editor, at each change; `text` is only read when it is needed. */
  edited(text: () => string, dirty: boolean): void;
  /** The editor in view, which outside changes go through; answers how to let go of it. */
  shows(replace: Replace): () => void;
  /** Reads the file again and follows it, or says in `theirs` that both changed. */
  check(): Promise<void>;
  /** Whether everything typed is on disk. */
  save(): Promise<boolean>;
  keepMine(): void;
  /** For a file that is gone, or text no more, this only drops the edits. */
  takeTheirs(): void;
  /** Turns to the text for a line, and to the preview for a heading. */
  goTo(place: Wanted): void;
  /** What was asked for is in view. */
  went(): void;
  /** What the editor keeps while its tab is behind: its undo steps, cursor and place. */
  kept?: unknown;
  /** The owner opened it, so the keyboard goes to it once. */
  focusNext: boolean;
}

export type OpenFiles = ReturnType<typeof createOpenFiles>;

const KEEP_AFTER_MS = 400;
/** How long unsaved text waits for a session that is not in the lists, as one of a device that is off may be. */
const LOST_AFTER_MS = 30 * 24 * 60 * 60_000;
const keyOf = (sessionId: string, path: string) => `${sessionId}\n${path}`;

/** The files open in tabs and what is unsaved in them, which lasts through a restart. Call inside a reactive root. */
export function createOpenFiles(conn: Connection, state: Pick<AppState, "lists" | "sessions" | "openFile">) {
  const files = new Map<string, OpenFile & { flush(): Promise<void>; letGo(): void; restore(text: string, base: Base): void }>();
  const [dirtyKeys, setDirtyKeys] = createSignal<ReadonlySet<string>>(new Set());
  /** Those whose unsaved text could not be kept for the next start. */
  const [unkeptKeys, setUnkeptKeys] = createSignal<ReadonlySet<string>>(new Set());
  const [saves, setSaves] = createSignal(0);
  const having = (key: string, has: boolean) => (now: ReadonlySet<string>) => {
    if (now.has(key) === has) return now;
    const next = new Set(now);
    if (has) next.add(key);
    else next.delete(key);
    return next;
  };
  const mark = (key: string, dirty: boolean) => setDirtyKeys(having(key, dirty));

  function make(sessionId: string, path: string) {
    const key = keyOf(sessionId, path);
    const [shown, setShown] = createSignal<Shown>({ state: "loading" });
    const [base, setBase] = createSignal<Base>({ text: "" });
    const [theirs, setTheirs] = createSignal<Theirs>();
    const [problem, setProblem] = createSignal<string>();
    const [wanted, setWanted] = createSignal<Wanted>();
    const [preview, showPreview] = createSignal<boolean>();
    const dirty = () => dirtyKeys().has(key);
    let current = () => "";
    let replace: Replace | undefined;
    /** Of a file that is not text. */
    let version: string | undefined;
    let keeping: ReturnType<typeof setTimeout> | undefined;
    let storing: Promise<void> = Promise.resolve();

    function store() {
      clearTimeout(keeping);
      keeping = undefined;
      const now = dirty() ? { sessionId, path, text: current(), base: base(), at_ms: Date.now() } : undefined;
      const mine = (now === undefined ? dropDraft(key) : keepDraft(key, now)).then((kept) => {
        if (storing === mine) setUnkeptKeys(having(key, now !== undefined && !kept));
      });
      storing = mine;
    }
    function setDirty(now: boolean) {
      const was = dirty();
      mark(key, now);
      if (now) keeping ??= setTimeout(store, KEEP_AFTER_MS);
      else if (was) store();
    }
    function put(texts: string[], undoable: boolean) {
      const text = texts.at(-1)!;
      current = () => text;
      if (replace === undefined) file.kept = undefined;
      else replace(texts, undoable);
    }
    /** `to` is what is on disk now. */
    function rebase(to: Base) {
      setBase(to);
      setDirty(current() !== to.text);
    }

    /** `other` is the version in `theirs` it was compared with, if any. */
    function follow({ version: at, content }: FileRead, other: string | undefined) {
      if (content.type === "same") {
        if (other === undefined) setTheirs();
        return;
      }
      if (content.type !== "text") {
        if (dirty()) return void setTheirs({ version: at });
        setTheirs();
        version = at;
        if (content.type === "image") setShown({ state: "image", src: `data:${content.media_type};base64,${content.data_base64}` });
        else setShown(content.type === "too_big" ? { state: "too_big", bytes: content.bytes } : { state: "other" });
        return;
      }
      const { text } = content;
      const now = { text, version: at };
      if (at === base().version || !dirty() || text === current()) {
        const outside = !dirty() && current() !== text;
        if (outside) put([text], false);
        rebase(now);
        setTheirs();
        setShown({ state: "text" });
      } else setTheirs(now);
    }

    async function look() {
      await restored;
      // Without edits there is nothing to choose, so it follows the file again.
      const other = dirty() ? theirs()?.version : undefined;
      const known = other ?? (shown().state === "text" ? base().version : version);
      try {
        const read = await conn.request("files.read", { session_id: sessionId, path, ...(known === undefined ? {} : { known }) });
        batch(() => follow(read, other));
      } catch (error) {
        if (error instanceof NotConnected) return;
        const gone = error instanceof RpcFailure && error.code === "not_found";
        batch(() => {
          if (gone && dirty()) {
            if (base().version !== undefined) setTheirs({});
          } else if (gone) {
            setTheirs();
            version = undefined;
            setShown({ state: "gone" });
          } else if (shown().state !== "text") setShown({ state: "failed", message: messageOf(error) });
        });
      }
    }

    async function write(): Promise<boolean> {
      await restored;
      if (theirs() !== undefined) return false;
      if (!dirty()) return true;
      const text = current();
      const at = base().version;
      try {
        const saved = await conn.request("files.write", {
          session_id: sessionId,
          path,
          text,
          ...(at === undefined ? {} : { version: at }),
        });
        batch(() => {
          rebase({ text, version: saved.version });
          setProblem();
          setSaves((times) => times + 1);
        });
        return !dirty();
      } catch (error) {
        if (error instanceof RpcFailure && error.code === "conflict") await look();
        else setProblem(messageOf(error));
        return false;
      }
    }

    // One at a time: a read under way during a save could answer with the text from before it.
    let last: Promise<unknown> = Promise.resolve();
    let looking = false;
    function inTurn<T>(work: () => Promise<T>): Promise<T> {
      const mine = last.then(work, work);
      last = mine;
      return mine;
    }

    const file = {
      sessionId,
      path,
      shown,
      base,
      dirty,
      theirs,
      problem,
      wanted,
      preview,
      showPreview: (on: boolean) => void showPreview(on),
      readTo: undefined as OpenFile["readTo"],
      focusNext: false,
      kept: undefined as unknown,
      text: () => current(),
      edited(text: () => string, now: boolean) {
        current = text;
        setDirty(now);
      },
      shows(to: Replace) {
        replace = to;
        return () => {
          if (replace === to) replace = undefined;
        };
      },
      async check() {
        if (looking) return;
        looking = true;
        await inTurn(look).finally(() => (looking = false));
      },
      save: () => inTurn(write),
      keepMine() {
        const other = theirs();
        if (other === undefined) return;
        const mine = current();
        batch(() => {
          if (other.text !== undefined) put([other.text, mine], true);
          setBase({ text: other.text ?? "", ...(other.version === undefined ? {} : { version: other.version }) });
          setDirty(true);
          setTheirs();
        });
      },
      takeTheirs() {
        const other = theirs();
        if (other === undefined) return;
        const { text, version: at } = other;
        batch(() => {
          setTheirs();
          if (text !== undefined) {
            put([text], true);
            rebase({ text, version: at });
            return;
          }
          put([""], false);
          rebase({ text: "" });
          setShown({ state: at === undefined ? "gone" : "loading" });
        });
        if (text === undefined) void file.check();
      },
      goTo(place: Wanted) {
        batch(() => {
          showPreview("heading" in place);
          setWanted({ ...place });
        });
      },
      went: () => setWanted(),
      async flush() {
        if (keeping !== undefined || unkeptKeys().has(key)) store();
        await storing;
      },
      /** Its text is kept no more; a later write would be over that of the file opened again. */
      letGo: () => clearTimeout(keeping),
      restore(text: string, from: Base) {
        batch(() => {
          current = () => text;
          setBase(from);
          mark(key, true);
          showPreview(false);
          setShown({ state: "text" });
        });
      },
    };
    return file;
  }

  function of(sessionId: string, path: string): OpenFile {
    const key = keyOf(sessionId, path);
    const known = files.get(key) ?? make(sessionId, path);
    files.set(key, known);
    return known;
  }

  const [waiting, setWaiting] = createSignal<Awaited<ReturnType<typeof keptDrafts>>>([]);
  const restored = keptDrafts().then((drafts) => {
    for (const { sessionId, path, text, base } of drafts) {
      of(sessionId, path);
      files.get(keyOf(sessionId, path))!.restore(text, base);
    }
    setWaiting(drafts);
  });
  // Its tab is remembered elsewhere and may be lost; unsaved text always gets one.
  createEffect(() => {
    if (state.lists().state !== "ready" || waiting().length === 0) return;
    const here = new Set(state.sessions().map((session) => session.id));
    const found = waiting().filter(({ sessionId }) => here.has(sessionId));
    const lost = waiting().filter(({ sessionId, at_ms }) => !here.has(sessionId) && Date.now() - at_ms > LOST_AFTER_MS);
    if (found.length + lost.length === 0) return;
    setWaiting((all) => all.filter((draft) => !found.includes(draft) && !lost.includes(draft)));
    for (const { sessionId, path } of found) state.openFile(sessionId, path, { behind: true });
    for (const { sessionId, path } of lost) forget(sessionId, path);
  });

  function forget(sessionId: string, path: string) {
    const key = keyOf(sessionId, path);
    files.get(key)?.letGo();
    files.delete(key);
    mark(key, false);
    setUnkeptKeys(having(key, false));
    void dropDraft(key);
  }

  function forgetSession(sessionId: string) {
    for (const file of [...files.values()]) if (file.sessionId === sessionId) forget(sessionId, file.path);
  }

  const flush = async () => void (await Promise.all([...files.values()].map((file) => file.flush())));
  const onHide = () => void flush();
  window.addEventListener("pagehide", onHide);
  onCleanup(onKeepNow(flush));
  onCleanup(() => {
    window.removeEventListener("pagehide", onHide);
    onHide();
  });

  const pathsOf = (keys: ReadonlySet<string>, sessionId?: string) =>
    [...keys].flatMap((key) => {
      const [of, path] = key.split("\n") as [string, string];
      return sessionId === undefined || of === sessionId ? [path] : [];
    });

  return {
    of,
    /** Goes up with each save. */
    saves,
    /** Drops what is unsaved in it too. */
    forget,
    forgetSession,
    dirty: (sessionId: string, path: string) => dirtyKeys().has(keyOf(sessionId, path)),
    /** The paths with unsaved text in one session. */
    unsaved: (sessionId: string) => pathsOf(dirtyKeys(), sessionId),
    /** The paths, in any session, whose unsaved text would be lost with the window. */
    unkept: () => pathsOf(unkeptKeys()),
    /** Resolves once everything unsaved is kept for the next start, or is in `unkept`. */
    flush,
  };
}
