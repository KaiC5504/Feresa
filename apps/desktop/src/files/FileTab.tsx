import { createComputed, createEffect, createMemo, createSignal, For, lazy, Match, on, onCleanup, onMount, Show, Suspense, Switch } from "solid-js";
import { ClaudeMark } from "../chat/ClaudeMark";
import { shownSize } from "../picker/listing";
import type { FileNote } from "../state/tabs";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";
import { isMarkdown, isProgram } from "./names";
import type { OpenFile } from "./openFiles";
import "./FileTab.css";

// The editor and its languages load with the first file, not with the window.
const TextEditor = lazy(() => import("./TextEditor").then((m) => ({ default: m.TextEditor })));
const FilePreview = lazy(() => import("./FilePreview").then((m) => ({ default: m.FilePreview })));

/** How often the file on screen is read again, so what changes it shows here. */
const LOOK_MS = 1_000;

/** A table is drawn in one go, since its columns are as wide as all of its rows need: at this many characters for a second or more. */
const MOST_TABLE = 300_000;

const hasHugeTable = (text: string) =>
  text.length > MOST_TABLE &&
  text.split(/\n[ \t]*\n/).some((part) => part.length > MOST_TABLE && /\n[ \t|:-]*-[ \t|:-]*\n/.test(part.slice(0, 10_000)));

/** One of the session's files: text to edit, or a picture. */
export function FileTab(props: {
  file: OpenFile;
  note: FileNote | undefined;
  /** Saves, then tells the chat that asked. */
  onDone(): Promise<void>;
  onRun(): void;
}) {
  const file = props.file;
  const [comparing, setComparing] = createSignal(false);
  const [finding, setFinding] = createSignal(0);
  const [sending, setSending] = createSignal(false);

  createComputed(() => {
    if (file.shown().state !== "text" || file.preview() !== undefined) return;
    // At a line there is something to do in the text.
    file.showPreview(isMarkdown(file.path) && props.note?.line === undefined && !hasHugeTable(file.base().text));
  });
  const previewing = () => file.preview() === true;
  const read = createMemo(() => {
    file.base();
    return previewing() ? file.text() : "";
  });
  const turnTo = () => (previewing() ? "Edit the text" : "Preview");
  const turn = () => {
    setComparing(false);
    file.focusNext = true;
    file.showPreview(!previewing());
  };
  const compare = () => {
    file.showPreview(false);
    setComparing((now) => !now);
  };

  onMount(() => {
    void file.check();
    const look = () => document.visibilityState === "visible" && void file.check();
    const timer = setInterval(look, LOOK_MS);
    window.addEventListener("focus", look);
    onCleanup(() => {
      clearInterval(timer);
      window.removeEventListener("focus", look);
    });
  });
  // From anywhere in the window: the keyboard may still be on the tab or in the tree.
  const onKeyDown = (event: KeyboardEvent) => {
    if (!event.ctrlKey || event.altKey || event.shiftKey || event.metaKey || file.shown().state !== "text") return;
    if (document.querySelector('[role="dialog"]') !== null) return;
    if (event.code === "KeyS") void file.save();
    else if (event.code === "KeyF" && !event.defaultPrevented) setFinding((times) => times + 1);
    else return;
    event.preventDefault();
  };
  window.addEventListener("keydown", onKeyDown);
  onCleanup(() => window.removeEventListener("keydown", onKeyDown));

  createEffect(on(file.theirs, (theirs) => theirs?.text === undefined && setComparing(false)));

  const parts = file.path.split("/");
  const state = () => {
    if (file.shown().state !== "text") return "";
    if (file.problem() !== undefined && file.dirty()) return "";
    return file.dirty() ? "Not saved · Ctrl+S" : "Saved";
  };
  const done = async () => {
    setSending(true);
    await props.onDone().finally(() => setSending(false));
  };
  const Note = (own: { class: string }) => (
    <div class={`file-note ${own.class}`} role="note">
      <ClaudeMark size={16} />
      <p>{props.note?.message}</p>
      <Button kind="primary" disabled={sending()} onClick={() => void done()}>
        Done
      </Button>
    </div>
  );
  const atLine = () => props.note?.line !== undefined && !previewing() && ["loading", "text"].includes(file.shown().state);
  /** Text has its Run in the head, beside what is typed. */
  const runs = () => isProgram(file.path) && ["other", "too_big"].includes(file.shown().state);
  const plain = () => {
    const shown = file.shown();
    if (shown.state === "failed") return shown.message;
    if (shown.state === "gone") return "This file is no longer there.";
    if (runs() && /\.exe$/i.test(file.path)) return "This file is a program.";
    if (shown.state === "other") return "This file is not text.";
    if (shown.state === "too_big") return `This file is too big to open here (${shownSize(shown.bytes)}).`;
    return undefined;
  };

  return (
    <section class="file-tab" aria-label={parts.at(-1)}>
      <header class="file-tab-head">
        <span class="file-tab-path" data-truncate title={file.path}>
          <For each={parts}>
            {(part, i) => (
              <>
                <Show when={i() > 0}>
                  <span class="file-tab-slash"> / </span>
                </Show>
                {part}
              </>
            )}
          </For>
        </span>
        <span class="file-tab-state" role="status">
          <Show when={file.dirty() && file.problem()} fallback={state()}>
            {(problem) => <span class="file-tab-problem">Not saved. {problem()}</span>}
          </Show>
        </span>
        <Show when={isMarkdown(file.path) && file.shown().state === "text"}>
          <button type="button" class="file-tab-view" aria-label={turnTo()} title={turnTo()} onClick={turn}>
            <Icon name={previewing() ? "pencil" : "eye"} />
          </button>
        </Show>
        <Show when={isProgram(file.path) && file.shown().state === "text"}>
          <button
            type="button"
            class="file-tab-view"
            aria-label="Run"
            title="Run"
            onClick={(event) => event.detail < 2 && props.onRun()}
          >
            <Icon name="play" />
          </button>
        </Show>
      </header>
      <Show when={file.theirs()}>
        {(theirs) => (
          <div class="file-note file-note-top" role="alert">
            <Show
              when={theirs().text !== undefined}
              fallback={
                <>
                  <p>
                    This file {theirs().version === undefined ? "was deleted" : "is no longer text"}, and your edits are
                    not saved.
                  </p>
                  <Button onClick={file.takeTheirs}>Drop my edits</Button>
                </>
              }
            >
              <p>
                {comparing()
                  ? "Red is in the file now, green is yours."
                  : "This file was changed meanwhile, and your edits are not saved."}
              </p>
              <Button onClick={compare}>{comparing() ? "Stop comparing" : "Compare"}</Button>
              <Button onClick={file.takeTheirs}>Take the new version</Button>
            </Show>
            <Button kind="primary" onClick={file.keepMine}>
              Keep mine
            </Button>
          </div>
        )}
      </Show>
      <Show when={props.note !== undefined && !atLine()}>
        <Note class="file-note-top" />
      </Show>
      <Switch>
        <Match when={file.shown().state === "text"}>
          <div class="file-tab-body">
            <Suspense>
              <TextEditor
                file={file}
                line={props.note?.line}
                note={<Note class="file-note-line" />}
                compare={comparing() ? file.theirs()?.text : undefined}
                finding={finding()}
                behind={previewing()}
              />
            </Suspense>
            <Show when={previewing()}>
              <Suspense>
                <FilePreview file={file} text={read()} finding={finding()} />
              </Suspense>
            </Show>
          </div>
        </Match>
        <Match when={file.shown().state === "image" && (file.shown() as { src: string })}>
          {(image) => (
            <div class="file-tab-picture">
              <img src={image().src} alt={parts.at(-1)} />
            </div>
          )}
        </Match>
        <Match when={plain()}>
          {(text) => (
            <div class="file-tab-plain">
              <p>{text()}</p>
              <Show when={runs()}>
                <Button kind="primary" onClick={() => props.onRun()}>
                  <Icon name="play" />
                  Run
                </Button>
              </Show>
            </div>
          )}
        </Match>
      </Switch>
    </section>
  );
}
