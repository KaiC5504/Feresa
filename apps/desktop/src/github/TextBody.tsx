import { Show } from "solid-js";
import { Markdown } from "../chat/Markdown";
import type { GithubAround } from "../protocol/GithubAround";
import { GithubHtml } from "./GithubHtml";
import { BODY, type ItemTools } from "./itemTools";
import { MarkdownField } from "./MarkdownField";
import { Reactions } from "./Reactions";

/** `now` is what the text says by now; absent when it is gone, and then only a cancel ends the edit. */
export function TextEditor(props: { id: string; now?: string; tools: ItemTools; onDone?(): void }) {
  const edit = () => props.tools.editing(props.id);
  const text = () => edit()?.text ?? "";
  const ready = () =>
    props.now !== undefined &&
    props.tools.isChanged(props.id, props.now) &&
    (props.id === BODY || text().trim() !== "") &&
    edit()?.saving !== true &&
    !props.tools.frozen();
  const end = () => {
    props.tools.endEdit(props.id);
    props.onDone?.();
  };
  return (
    <MarkdownField
      label={props.id === BODY ? "Description" : "Edit the comment"}
      tall
      value={text()}
      readOnly={edit()?.saving}
      onInput={(value) => props.tools.type(props.id, value)}
      onReady={(field) => props.tools.onField(props.id, field)}
      onKeyDown={(event) => {
        if (event.key === "Escape" && !props.tools.isChanged(props.id, props.now ?? "")) end();
      }}
      bar={
        <>
          <Show when={props.now === undefined ? "This comment is gone. Copy what you need of the text." : edit()?.problem}>
            {(problem) => (
              <span class="gh-error" role="alert">
                {problem()}
              </span>
            )}
          </Show>
          <button type="button" class="gh-pill gh-ghost" disabled={edit()?.saving} onClick={end}>
            Cancel
          </button>
          <button
            type="button"
            class="gh-pill gh-primary"
            disabled={!ready()}
            onClick={() => void props.tools.save(props.id, props.now ?? "").then((saved) => saved && props.onDone?.())}
          >
            {edit()?.saving ? "Saving…" : edit()?.overtaken ? "Save over it" : "Save"}
          </button>
        </>
      }
    />
  );
}

/** What somebody wrote, or its editor, and the reactions under it. */
export function TextBody(props: {
  id: string;
  html: string;
  markdown?: string;
  around: GithubAround;
  projectId: string;
  tools: ItemTools;
  /** What stands for no text at all; without it nothing does. */
  empty?: string;
  onEdited?(): void;
}) {
  const edit = () => props.tools.editing(props.id);
  const isEmpty = () => props.html.trim() === "" && (props.markdown ?? "").trim() === "";
  return (
    <>
      <Show when={edit() !== undefined}>
        <div class="gh-text-edit">
          <TextEditor id={props.id} now={props.markdown ?? ""} tools={props.tools} onDone={props.onEdited} />
        </div>
      </Show>
      <Show when={edit() === undefined || edit()?.overtaken}>
        <Show when={!isEmpty()} fallback={<Show when={props.empty}>{(words) => <p class="gh-empty-body">{words()}</p>}</Show>}>
          <Show
            when={props.html.trim() !== ""}
            fallback={
              <div class="gh-written">
                <Markdown text={props.markdown ?? ""} done />
              </div>
            }
          >
            <GithubHtml html={props.html} projectId={props.projectId} />
          </Show>
        </Show>
      </Show>
      <Show when={edit() === undefined && (!isEmpty() || props.empty !== undefined || props.around.reactions.length > 0)}>
        <Reactions id={props.id} around={props.around} tools={props.tools} />
      </Show>
    </>
  );
}
