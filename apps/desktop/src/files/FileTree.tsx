import { createEffect, createMemo, createSignal, For, on, onCleanup, Show } from "solid-js";
import { RpcFailure, useConnection } from "../client/connection";
import { createChangesStore } from "../panel/changesStore";
import type { FileChange } from "../protocol/FileChange";
import type { FolderListing } from "../protocol/FolderListing";
import { messageOf } from "../state/app";
import { Icon } from "../ui/Icon";
import { isProgram } from "./names";
import "./FileTree.css";

const OPEN_KEY = "feresa.tree";
/** The folders open in as many sessions are remembered. */
const SESSIONS_KEPT = 50;
/** While a chat works, files come and go. */
const LOOK_MS = 5_000;
const FOUND_MOST = 100;
const TYPED_MS = 120;

const PICTURE = /\.(png|jpe?g|gif|webp|avif|bmp|ico)$/i;
const MARK: Record<FileChange, { letter: string; word: string } | undefined> = {
  added: { letter: "A", word: "new" },
  modified: { letter: "M", word: "changed" },
  renamed: { letter: "M", word: "renamed" },
  deleted: undefined,
};

type Row =
  | { kind: "folder"; path: string; name: string; depth: number; ignored: boolean; open: boolean }
  | { kind: "file"; path: string; name: string; depth: number; ignored: boolean; where?: string }
  | { kind: "more"; path: string; name: string; depth: number };

function openFolders(): [string, string[]][] {
  try {
    const kept: unknown = JSON.parse(localStorage.getItem(OPEN_KEY) ?? "[]");
    return Array.isArray(kept) ? kept.filter((one) => Array.isArray(one) && Array.isArray(one[1])) : [];
  } catch {
    return [];
  }
}

function keepOpen(sessionId: string, open: string[]) {
  const others = openFolders().filter(([id]) => id !== sessionId);
  try {
    localStorage.setItem(OPEN_KEY, JSON.stringify([[sessionId, open], ...others].slice(0, SESSIONS_KEPT)));
  } catch {
    // A full or blocked storage only forgets which folders were open.
  }
}

const parentOf = (path: string) => path.slice(0, Math.max(0, path.lastIndexOf("/")));

/** The folder the session works in, in place of the panel's cards. */
export function FileTree(props: {
  sessionId: string;
  /** Where the session works now. */
  folder: string | undefined;
  working: boolean;
  /** Goes up with each file saved here, which can change what is marked. */
  saves: number;
  /** The file in the tab in front. */
  shown: string | undefined;
  onOpen(path: string): void;
  onRun(path: string): void;
}) {
  const conn = useConnection();
  const changes = createChangesStore(conn, props.sessionId, () => props.folder);
  const [listings, setListings] = createSignal<ReadonlyMap<string, FolderListing>>(new Map());
  const [open, setOpen] = createSignal<ReadonlySet<string>>(
    new Set(openFolders().find(([id]) => id === props.sessionId)?.[1]),
  );
  const [problem, setProblem] = createSignal<string>();
  const [query, setQuery] = createSignal("");
  const [found, setFound] = createSignal<string[]>();
  const [at, setAt] = createSignal<string>();
  let rowsBox!: HTMLDivElement;
  let gone = false;
  onCleanup(() => (gone = true));

  async function list(folder: string) {
    const from = props.folder;
    try {
      const listing = await conn.request("files.folder", { session_id: props.sessionId, folder });
      if (gone || from !== props.folder) return;
      setListings((all) => {
        // The same rows again would only make the page do them over.
        if (JSON.stringify(all.get(folder)) === JSON.stringify(listing)) return all;
        return new Map(all).set(folder, listing);
      });
      if (folder === "") setProblem();
    } catch (error) {
      if (gone || from !== props.folder) return;
      if (folder === "") setProblem(messageOf(error));
      else if (error instanceof RpcFailure && error.code === "not_found") toggle(folder, false);
    }
  }
  const listAll = () => void Promise.all(["", ...open()].map(list));

  function toggle(folder: string, to = !open().has(folder)) {
    if (open().has(folder) === to) return;
    const next = new Set(open());
    if (to) next.add(folder);
    else next.delete(folder);
    setOpen(next);
    keepOpen(props.sessionId, [...next]);
    if (to) void list(folder);
  }

  createEffect(
    on(
      createMemo(() => props.folder),
      () => {
        setListings(new Map());
        listAll();
      },
    ),
  );
  createEffect(on(changes.changes, listAll, { defer: true }));
  createEffect(on(() => props.saves, () => void changes.refresh(), { defer: true }));
  createEffect(() => {
    if (!props.working) return;
    const timer = setInterval(() => document.visibilityState === "visible" && listAll(), LOOK_MS);
    onCleanup(() => clearInterval(timer));
  });

  createEffect(
    on(query, (text) => {
      if (text.trim() === "") return void setFound();
      let current = true;
      onCleanup(() => (current = false));
      const timer = setTimeout(() => {
        const asked = { session_id: props.sessionId, query: text.trim(), limit: FOUND_MOST, works_in: true };
        conn.request("files.search", asked).then(
          (paths) => current && setFound(paths),
          (error: unknown) => current && setProblem(messageOf(error)),
        );
      }, TYPED_MS);
      onCleanup(() => clearTimeout(timer));
    }),
  );

  const marks = createMemo(() => {
    const files = new Map<string, NonNullable<(typeof MARK)[FileChange]>>();
    const folders = new Set<string>();
    for (const { path, change } of changes.changes()?.files ?? []) {
      const mark = MARK[change];
      if (mark !== undefined) files.set(path, mark);
      for (let folder = parentOf(path); folder !== ""; folder = parentOf(folder)) folders.add(folder);
    }
    return { files, folders };
  });

  const rows = createMemo<Row[]>(() => {
    const matches = found();
    if (matches !== undefined)
      return matches.map((path) => ({
        kind: "file",
        path,
        name: path.split("/").pop()!,
        where: parentOf(path),
        depth: 0,
        ignored: false,
      }));
    const out: Row[] = [];
    const add = (folder: string, depth: number, within: boolean) => {
      const listing = listings().get(folder);
      if (listing === undefined) return;
      for (const entry of listing.entries) {
        const path = folder === "" ? entry.name : `${folder}/${entry.name}`;
        const ignored = within || entry.ignored;
        if (!entry.folder) {
          out.push({ kind: "file", path, name: entry.name, depth, ignored });
          continue;
        }
        const isOpen = open().has(path);
        out.push({ kind: "folder", path, name: entry.name, depth, ignored, open: isOpen });
        if (isOpen) add(path, depth + 1, ignored);
      }
      if (listing.more > 0) out.push({ kind: "more", path: `${folder}/…`, name: `and ${listing.more} more`, depth });
    };
    add("", 0, false);
    return out;
  });
  // Keyed by path, so a row keeps its element, and the focus, while others come and go.
  const paths = createMemo(() => rows().map((row) => row.path));
  const byPath = createMemo(() => new Map(rows().map((row) => [row.path, row])));
  /** The one row Tab goes to. */
  const entry = () => (byPath().has(at() ?? "") ? at() : byPath().has(props.shown ?? "") ? props.shown : paths()[0]);

  function focusRow(path: string | undefined) {
    if (path === undefined) return;
    setAt(path);
    rowsBox.querySelector<HTMLElement>(`[data-path="${CSS.escape(path)}"]`)?.focus();
  }
  const act = (row: Row) => (row.kind === "folder" ? toggle(row.path) : row.kind === "file" && props.onOpen(row.path));

  function onKeyDown(event: KeyboardEvent) {
    const path = (event.target as HTMLElement).dataset.path;
    const row = path === undefined ? undefined : byPath().get(path);
    if (row === undefined || event.ctrlKey || event.altKey) return;
    const index = paths().indexOf(row.path);
    const folder = row.kind === "folder" ? row : undefined;
    if (event.key === "ArrowDown") focusRow(paths()[index + 1]);
    else if (event.key === "ArrowUp") focusRow(paths()[index - 1]);
    else if (event.key === "Home") focusRow(paths()[0]);
    else if (event.key === "End") focusRow(paths().at(-1));
    else if (event.key === "ArrowRight") folder && (folder.open ? focusRow(paths()[index + 1]) : toggle(folder.path, true));
    else if (event.key === "ArrowLeft") {
      if (folder?.open) toggle(folder.path, false);
      else if (byPath().has(parentOf(row.path))) focusRow(parentOf(row.path));
    } else return;
    event.preventDefault();
  }

  return (
    <section class="tree" aria-label="Files">
      <label class="page-search tree-find">
        <Icon name="find" />
        <input
          class="tree-find-box"
          type="text"
          placeholder="Find a file"
          aria-label="Find a file"
          autocomplete="off"
          spellcheck={false}
          value={query()}
          onInput={(event) => setQuery(event.currentTarget.value)}
          onKeyDown={(event) => {
            const [first] = rows();
            if (event.key === "Escape") setQuery("");
            else if (event.key === "ArrowDown") focusRow(paths()[0]);
            else if (event.key === "Enter" && found() !== undefined && first !== undefined) act(first);
            else return;
            event.preventDefault();
          }}
        />
      </label>
      <Show when={problem()}>{(text) => <p class="tree-none">{text()}</p>}</Show>
      <Show when={found()?.length === 0}>
        <p class="tree-none">No file by that name</p>
      </Show>
      <div class="tree-rows" role="tree" aria-label="Files" ref={rowsBox} onKeyDown={onKeyDown}>
        <For each={paths()}>
          {(path) => {
            const row = createMemo<Row>((before) => byPath().get(path) ?? before!);
            const folder = () => {
              const one = row();
              return one.kind === "folder" ? one : undefined;
            };
            const mark = () => (row().kind === "file" ? marks().files.get(path) : undefined);
            const runs = () => row().kind === "file" && isProgram(path);
            const holds = () => folder()?.open === false && marks().folders.has(path);
            return (
              <Show
                when={row().kind !== "more"}
                fallback={
                  <p class="tree-more" style={{ "--depth": row().depth }}>
                    {row().name}
                  </p>
                }
              >
                <div class="tree-line" role="none" classList={{ "tree-line-runs": runs() }}>
                  <button
                    type="button"
                    role="treeitem"
                    class="tree-row"
                    classList={{
                      "tree-row-on": row().kind === "file" && path === props.shown,
                      "tree-row-ignored": (row() as { ignored?: boolean }).ignored,
                    }}
                    style={{ "--depth": row().depth }}
                    data-path={path}
                    tabindex={path === entry() ? 0 : -1}
                    aria-level={row().depth + 1}
                    aria-expanded={folder()?.open}
                    aria-selected={path === props.shown}
                    title={mark() === undefined ? path : `${path} (${mark()!.word})`}
                    onFocus={() => setAt(path)}
                    onClick={() => act(row())}
                  >
                    <Show when={found() === undefined}>
                      <span class="tree-fold">
                        <Show when={folder()}>
                          <Icon name="forward" />
                        </Show>
                      </span>
                    </Show>
                    <Icon name={folder() ? (folder()!.open ? "folder-open" : "folder") : PICTURE.test(path) ? "picture" : "file"} />
                    <span class="tree-name" data-truncate>
                      {row().name}
                      <Show when={(row() as { where?: string }).where}>{(where) => <small>{where()}</small>}</Show>
                    </span>
                    <Show when={mark()}>
                      {(mark) => (
                        <span class={`tree-mark tree-mark-${mark().letter}`} aria-label={mark().word}>
                          {mark().letter}
                        </span>
                      )}
                    </Show>
                    <Show when={holds()}>
                      <span class="tree-dot" role="img" aria-label="has changes" />
                    </Show>
                  </button>
                  <Show when={runs()}>
                    <button
                      type="button"
                      class="tree-run"
                      tabindex={path === entry() ? 0 : -1}
                      aria-label={`Run ${row().name}`}
                      title="Run"
                      onClick={(event) => event.detail < 2 && props.onRun(path)}
                    >
                      <Icon name="play" />
                    </button>
                  </Show>
                </div>
              </Show>
            );
          }}
        </For>
      </div>
    </section>
  );
}
