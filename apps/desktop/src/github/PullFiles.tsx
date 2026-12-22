import { createSignal, For, onMount, Show } from "solid-js";
import { Counts, DiffView } from "../chat/DiffView";
import type { FileDiff } from "../protocol/FileDiff";
import { Problem, SkeletonRows } from "./parts";
import type { GithubStore } from "./store";

/** Why a file has no diff to show: GitHub sends no patch for binary files or very large ones. */
function noPreview(file: FileDiff): string | undefined {
  if (file.hunks.length > 0) return undefined;
  if (file.added + file.removed > 0) return "Too large for a preview";
  return file.change === "renamed" ? "Renamed, no changes" : "Binary file, no preview";
}

/**
 * The changed files on the left, the picked one's diff on the right, in the diff tab's style. It
 * goes under the page's column, not in it, and uses the whole window.
 */
export function PullFiles(props: { store: GithubStore; projectId: string; number: number }) {
  const load = () => props.store.files(props.projectId, props.number);
  const [picked, setPicked] = createSignal(0);
  onMount(() => props.store.openFiles(props.projectId, props.number));

  return (
    <>
      <Show when={load()?.state === "failed" && load()?.message}>
        {(message) => (
          <div class="gh-in">
            <Problem message={message()} onRetry={() => props.store.loadFiles(props.projectId, props.number)} />
          </div>
        )}
      </Show>
      <Show
        when={load()?.value}
        fallback={
          <Show when={load()?.state !== "failed"}>
            <div class="gh-in">
              <SkeletonRows count={3} />
            </div>
          </Show>
        }
      >
        {(files) => (
          <Show
            when={files().length > 0}
            fallback={
              <div class="gh-in">
                <p class="gh-note">No files changed.</p>
              </div>
            }
          >
            <div class="gh-files">
              <div class="gh-file-list" role="tablist" aria-label="Files" aria-orientation="vertical">
                <For each={files()}>
                  {(file, i) => (
                    <button
                      type="button"
                      role="tab"
                      title={file.path}
                      aria-selected={i() === picked()}
                      onClick={() => setPicked(i())}
                    >
                      <span class="gh-file-name">{file.path.split("/").pop()}</span>
                      <Counts added={file.added} removed={file.removed} />
                    </button>
                  )}
                </For>
              </div>
              <Show when={files()[Math.min(picked(), files().length - 1)]} keyed>
                {(file) => (
                  <div role="tabpanel" aria-label={file.path}>
                    <Show
                      when={noPreview(file)}
                      fallback={<DiffView files={[file]} highlight cutText="The rest of this file is on GitHub." />}
                    >
                      {(why) => (
                        <section class="diff-file">
                          <header class="diff-head">
                            <code class="diff-path">{file.path}</code>
                            <Counts added={file.added} removed={file.removed} />
                          </header>
                          <p class="gh-file-note">{why()}</p>
                        </section>
                      )}
                    </Show>
                  </div>
                )}
              </Show>
            </div>
          </Show>
        )}
      </Show>
    </>
  );
}
