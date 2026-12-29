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
  let panel: HTMLDivElement | undefined;
  const scroller = () => panel?.querySelector(".diff-body");
  // A refresh that changes the open file draws its diff again; the reader stays where they were.
  let place = { path: "", top: 0, left: 0 };
  const keepPlace = (path: string) =>
    onMount(() => {
      if (place.path === path) scroller()?.scrollTo(place.left, place.top);
      else place = { path, top: 0, left: 0 };
    });
  // A picked file's button keeps the focus, and the diff it opened is what these keys are for.
  const pageDiff = (event: KeyboardEvent) => {
    const body = scroller();
    if (!body || (event.key !== "PageDown" && event.key !== "PageUp")) return;
    event.preventDefault();
    body.scrollBy(0, (event.key === "PageDown" ? 0.9 : -0.9) * body.clientHeight);
  };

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
              <div
                class="gh-file-list ui-stack"
                role="tablist"
                aria-label="Files"
                aria-orientation="vertical"
                onKeyDown={pageDiff}
              >
                <For each={files()}>
                  {(file, i) => (
                    <button
                      type="button"
                      class="ui-row"
                      role="tab"
                      title={file.path}
                      aria-selected={i() === picked()}
                      onClick={() => setPicked(i())}
                    >
                      <span class="gh-file-name ui-cut">{file.path.split("/").pop()}</span>
                      <Counts added={file.added} removed={file.removed} />
                    </button>
                  )}
                </For>
              </div>
              <Show when={files()[Math.min(picked(), files().length - 1)]} keyed>
                {(file) => {
                  keepPlace(file.path);
                  return (
                    <div
                      ref={panel}
                      role="tabpanel"
                      aria-label={file.path}
                      on:scroll={{
                        capture: true,
                        handleEvent: (event: Event) => {
                          const body = event.target as Element;
                          place = { path: file.path, top: body.scrollTop, left: body.scrollLeft };
                        },
                      }}
                    >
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
                  );
                }}
              </Show>
            </div>
          </Show>
        )}
      </Show>
    </>
  );
}
