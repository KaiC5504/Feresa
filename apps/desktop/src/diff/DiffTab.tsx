import { createEffect, createSignal, For, Show } from "solid-js";
import { useConnection } from "../client/connection";
import { Counts, type DiffLayout, DiffView } from "../chat/DiffView";
import { createChangesStore } from "../panel/changesStore";
import type { ChangedFile } from "../protocol/ChangedFile";
import type { FileDiff } from "../protocol/FileDiff";
import { messageOf } from "../state/app";
import "./DiffTab.css";

const LAYOUT_KEY = "feresa.diff.layout";
const FILE_LINES = 5000;
const ALL_LINES = 20_000;

type Shown =
  | { path: string; state: "binary" }
  | { path: string; state: "loading" }
  | { path: string; state: "failed"; message: string }
  | { path: string; state: "ready"; diff: FileDiff };

const lineCount = (diff: FileDiff) => diff.hunks.reduce((sum, hunk) => sum + hunk.lines.length, 0);

/**
 * One changed file, or every changed file in order when `path` is `*`. It reads the list again on the
 * changes mark's triggers, and each file's diff is asked for at once and shown as it arrives.
 */
export function DiffTab(props: { sessionId: string; path: string; workdir?: string; onOpen?: (path: string) => void }) {
  const conn = useConnection();
  const changes = createChangesStore(conn, props.sessionId, () => props.workdir);
  const [layout, setLayout] = createSignal<DiffLayout>(localStorage.getItem(LAYOUT_KEY) === "split" ? "split" : "unified");
  const [files, setFiles] = createSignal<Shown[]>([]);
  let round = 0;

  createEffect(() => {
    const list = changes.changes();
    if (list === undefined) return;
    const mine = ++round;
    const wanted: ChangedFile[] = props.path === "*" ? list.files : list.files.filter((f) => f.path === props.path);
    setFiles(wanted.map((f) => (f.binary ? { path: f.path, state: "binary" } : { path: f.path, state: "loading" })));
    const settle = (path: string, shown: Shown) => {
      if (mine === round) setFiles((now) => now.map((f) => (f.path === path ? shown : f)));
    };
    for (const file of wanted) {
      if (file.binary) continue;
      conn
        .request("changes.diff", { session_id: props.sessionId, path: file.path })
        .then((diff) => settle(file.path, { path: file.path, state: "ready", diff }))
        .catch((error: unknown) => settle(file.path, { path: file.path, state: "failed", message: messageOf(error) }));
    }
  });

  const pick = (next: DiffLayout) => {
    setLayout(next);
    try {
      localStorage.setItem(LAYOUT_KEY, next);
    } catch {
      // A full or blocked storage only forgets the choice for the next start.
    }
  };
  const ready = () => files().flatMap((f) => (f.state === "ready" ? [f.diff] : []));
  const totals = () =>
    ready().reduce((sum, d) => ({ added: sum.added + d.added, removed: sum.removed + d.removed }), { added: 0, removed: 0 });
  // "All changes" stops at a total line count; each file before the cut gets what is left of it.
  const budgets = () => {
    let left = props.path === "*" ? ALL_LINES : FILE_LINES;
    return files().map((f) => {
      const budget = left;
      if (f.state === "ready") left -= Math.min(left, lineCount(f.diff));
      return budget;
    });
  };
  const canOpen = (path: string) => changes.changes()?.files.some((f) => f.path === path && f.change !== "deleted");
  const cutAll = () => props.path === "*" && budgets().some((b) => b <= 0);

  return (
    <section class="diff-tab" aria-label="Diff">
      <header class="diff-tab-head">
        <code class="diff-tab-path" data-truncate>
          {props.path === "*" ? "All changes" : props.path}
        </code>
        <Counts added={totals().added} removed={totals().removed} />
        <div class="diff-tab-switch" role="group" aria-label="Layout">
          <button type="button" aria-pressed={layout() === "unified"} onClick={() => pick("unified")}>
            Unified
          </button>
          <button type="button" aria-pressed={layout() === "split"} onClick={() => pick("split")}>
            Side by side
          </button>
        </div>
      </header>
      <div class="diff-tab-body">
        <Show when={changes.problem()}>{(text) => <p class="diff-tab-note">{text()}</p>}</Show>
        <Show when={changes.changes()}>
          {(list) => (
            <Show when={list().is_git} fallback={<p class="diff-tab-note">This folder is not a git repository</p>}>
              <Show when={files().length > 0} fallback={<p class="diff-tab-note">No changes</p>}>
                <For each={files()}>
                  {(file, i) => (
                    <Show when={budgets()[i()]! > 0}>
                      {file.state === "binary" ? (
                        <p class="diff-tab-note">
                          <code>
                            <Show when={canOpen(file.path) && props.onOpen} fallback={file.path}>
                              {(open) => (
                                <button type="button" class="diff-open" onClick={() => open()(file.path)}>
                                  {file.path}
                                </button>
                              )}
                            </Show>
                          </code>
                          : Binary file
                        </p>
                      ) : file.state === "loading" ? (
                        <p class="diff-tab-note">
                          <code>{file.path}</code>
                        </p>
                      ) : file.state === "failed" ? (
                        <p class="diff-tab-note">
                          <code>{file.path}</code>: {file.message}
                        </p>
                      ) : (
                        <DiffView
                          files={[file.diff]}
                          layout={layout()}
                          maxLines={budgets()[i()]!}
                          cutText={props.path === "*" ? "Diff cut at 20,000 lines" : "Diff cut at 5,000 lines"}
                          workdir={props.workdir}
                          highlight
                          onOpen={props.onOpen}
                        />
                      )}
                    </Show>
                  )}
                </For>
                <Show when={cutAll()}>
                  <p class="diff-tab-note">Diff cut at 20,000 lines</p>
                </Show>
              </Show>
            </Show>
          )}
        </Show>
      </div>
    </section>
  );
}
