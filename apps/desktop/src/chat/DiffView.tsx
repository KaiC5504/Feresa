import { createSignal, For, onCleanup, Show } from "solid-js";
import type { FileDiff } from "../protocol/FileDiff";
import type { Hunk } from "../protocol/Hunk";
import type { LineKind } from "../protocol/LineKind";
import "./DiffView.css";
import { highlight } from "./CodeBlock";
import { ChatIcon } from "./icons";
import { shownPath } from "./paths";

type Numbered = { kind: LineKind; text: string; old?: number; new?: number };

function numbered(hunk: Hunk): Numbered[] {
  let old = hunk.old_start;
  let now = hunk.new_start;
  return hunk.lines.map((line) => {
    if (line.kind === "add") return { ...line, new: now++ };
    if (line.kind === "del") return { ...line, old: old++ };
    return { ...line, old: old++, new: now++ };
  });
}

/** More lines than this per file would make opening the step stall the page. */
const MAX_LINES = 2000;

/** The file's hunks, numbered, cut off after `max` lines in all. */
function shownHunks(file: FileDiff, max: number): { hunks: Numbered[][]; cut: boolean } {
  const hunks: Numbered[][] = [];
  let left = max;
  for (const hunk of file.hunks) {
    if (left <= 0) return { hunks, cut: true };
    const lines = numbered(hunk);
    hunks.push(lines.slice(0, left));
    left -= lines.length;
  }
  return { hunks, cut: left < 0 };
}

const sign: Record<LineKind, string> = { add: "+", del: "-", context: " " };

export function Counts(props: { added: number; removed: number }) {
  return (
    <span class="diff-counts">
      <Show when={props.added > 0 || props.removed === 0}>
        <b class="diff-added">+{props.added}</b>
      </Show>
      <Show when={props.removed > 0}>
        <b class="diff-removed">−{props.removed}</b>
      </Show>
    </span>
  );
}

export type DiffLayout = "unified" | "split";

type Pair = { left?: Numbered; right?: Numbered };

/** Side by side: context on both sides, each run of removed lines beside the added lines that follow it. */
function pairs(lines: Numbered[]): Pair[] {
  const out: Pair[] = [];
  for (let i = 0; i < lines.length; ) {
    const line = lines[i]!;
    if (line.kind === "context") {
      out.push({ left: line, right: line });
      i++;
      continue;
    }
    const dels: Numbered[] = [];
    const adds: Numbered[] = [];
    while (lines[i]?.kind === "del") dels.push(lines[i++]!);
    while (lines[i]?.kind === "add") adds.push(lines[i++]!);
    for (let k = 0; k < Math.max(dels.length, adds.length); k++) out.push({ left: dels[k], right: adds[k] });
  }
  return out;
}

/** Highlighted HTML per line of each hunk, worked out one hunk per task so a long file never stalls typing. */
function useHighlight(hunks: Numbered[][], path: string, on: boolean) {
  const [html, setHtml] = createSignal<(string | undefined)[][]>([]);
  if (on) {
    const lang = path.split(/[\/]/).pop()?.split(".").pop() ?? "";
    let live = true;
    onCleanup(() => {
      live = false;
    });
    void (async () => {
      for (const [i, hunk] of hunks.entries()) {
        const lines = await Promise.all(hunk.map((line) => highlight(line.text, lang)));
        if (!live || lines.every((line) => line === undefined)) return;
        setHtml((now) => {
          const next = [...now];
          next[i] = lines;
          return next;
        });
      }
    })();
  }
  return (hunk: number, line: number) => html()[hunk]?.[line];
}

function Code(props: { text: string; html?: string; class: string }) {
  return (
    <Show when={props.html} fallback={<span class={props.class}>{props.text}</span>}>
      {(html) => <span class={`${props.class} hljs`} innerHTML={html()} />}
    </Show>
  );
}

function SplitSide(props: { hunks: Numbered[][]; side: "left" | "right"; html(hunk: number, line: number): string | undefined }) {
  return (
    <div class="diff-split-side">
      <div class="diff-lines">
        <For each={props.hunks}>
          {(hunk, h) => (
            <For each={pairs(hunk)}>
              {(pair) => {
                const line = props.side === "left" ? pair.left : pair.right;
                const index = line === undefined ? -1 : hunk.indexOf(line);
                return (
                  <div class={`diff-line diff-line-${line?.kind ?? "none"}`}>
                    <span class="diff-num">{(props.side === "left" ? line?.old : line?.new) ?? ""}</span>
                    <Code class="diff-text" text={line?.text ?? ""} html={index < 0 ? undefined : props.html(h(), index)} />
                  </div>
                );
              }}
            </For>
          )}
        </For>
      </div>
    </div>
  );
}

function FileView(props: {
  file: FileDiff;
  layout: DiffLayout;
  maxLines: number;
  cutText: string;
  workdir?: string;
  highlight: boolean;
  onOpen?: (path: string) => void;
}) {
  const file = props.file;
  const shown = shownHunks(file, props.maxLines);
  const html = useHighlight(shown.hunks, file.path, props.highlight);
  const named = (path: string) => shownPath(path, props.workdir);
  const full = file.old_path !== undefined ? `${file.old_path} → ${file.path}` : file.path;
  const name = file.old_path !== undefined ? `${named(file.old_path)} → ${named(file.path)}` : named(file.path);
  return (
    <section class="diff-file">
      <header class="diff-head">
        <ChatIcon name="file" />
        <code class="diff-path" data-truncate title={full}>
          <Show when={file.change !== "deleted" && props.onOpen} fallback={name}>
            {(open) => (
              <button type="button" class="diff-open" onClick={() => open()(file.path)}>
                {name}
              </button>
            )}
          </Show>
        </code>
        <Counts added={file.added} removed={file.removed} />
      </header>
      <Show
        when={props.layout === "split"}
        fallback={
          <div class="diff-body">
            <div class="diff-lines">
              <For each={shown.hunks}>
                {(hunk, h) => (
                  <>
                    <Show when={h() > 0}>
                      <div class="diff-gap" aria-hidden="true">
                        ⋯
                      </div>
                    </Show>
                    <For each={hunk}>
                      {(line, i) => (
                        <div class={`diff-line diff-line-${line.kind}`}>
                          <span class="diff-num">{line.old ?? ""}</span>
                          <span class="diff-num">{line.new ?? ""}</span>
                          <span class="diff-sign">{sign[line.kind]}</span>
                          <Code class="diff-text" text={line.text} html={html(h(), i())} />
                        </div>
                      )}
                    </For>
                  </>
                )}
              </For>
            </div>
          </div>
        }
      >
        <div class="diff-split">
          <SplitSide hunks={shown.hunks} side="left" html={html} />
          <SplitSide hunks={shown.hunks} side="right" html={html} />
        </div>
      </Show>
      <Show when={file.truncated || shown.cut}>
        <p class="diff-more">{props.cutText}</p>
      </Show>
    </section>
  );
}

/** `workdir` is the session's folder: file names are shown from it. */
export function DiffView(props: {
  files: FileDiff[];
  layout?: DiffLayout;
  maxLines?: number;
  cutText?: string;
  workdir?: string;
  /** Colours the code by the file's extension, as the diff tab does. */
  highlight?: boolean;
  /** Opens the file itself, where its name leads to it. */
  onOpen?: (path: string) => void;
}) {
  return (
    <div class="diff">
      <For each={props.files}>
        {(file) => (
          <FileView
            file={file}
            layout={props.layout ?? "unified"}
            maxLines={props.maxLines ?? MAX_LINES}
            cutText={props.cutText ?? "The rest of this change is too long to show here."}
            workdir={props.workdir}
            highlight={props.highlight === true}
            onOpen={props.onOpen}
          />
        )}
      </For>
    </div>
  );
}