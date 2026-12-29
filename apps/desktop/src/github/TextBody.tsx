import { For, Show } from "solid-js";
import { Markdown } from "../chat/Markdown";
import type { GithubAround } from "../protocol/GithubAround";
import { Alert } from "../ui/Alert";
import { GithubHtml } from "./GithubHtml";
import { BODY, type ItemTools } from "./itemTools";
import { MarkdownField } from "./MarkdownField";
import { GhButton } from "./parts";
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
          <Alert as="span" class="gh-error" text={props.now === undefined ? "This comment is gone. Copy what you need of the text." : edit()?.problem} />
          <GhButton kind="ghost" disabled={edit()?.saving} onClick={end}>Cancel</GhButton>
          <GhButton
            kind="primary"
            disabled={!ready()}
            onClick={() => void props.tools.save(props.id, props.now ?? "").then((saved) => saved && props.onDone?.())}
          >
            {edit()?.saving ? "Saving…" : edit()?.overtaken ? "Save over it" : "Save"}
          </GhButton>
        </>
      }
    />
  );
}

/** A text of the item with its writer. One Feresa keeps itself has no `body_html`. */
export type Written = { id: string; author: string; body_html: string; markdown?: string; around: GithubAround };

/** What somebody wrote, or its editor, and the reactions under it. */
export function TextBody(props: {
  text: Written;
  projectId: string;
  tools: ItemTools;
  /** What stands for no text at all; without it nothing does. */
  empty?: string;
  onEdited?(): void;
}) {
  const edit = () => props.tools.editing(props.text.id);
  const isEmpty = () => props.text.body_html.trim() === "" && (props.text.markdown ?? "").trim() === "";
  return (
    <>
      <Show when={edit() !== undefined}>
        <div class="gh-text-edit">
          <TextEditor id={props.text.id} now={props.text.markdown ?? ""} tools={props.tools} onDone={props.onEdited} />
        </div>
      </Show>
      <Show when={edit() === undefined || edit()?.overtaken}>
        <Show when={!isEmpty()} fallback={<Show when={props.empty}>{(words) => <p class="gh-empty-body">{words()}</p>}</Show>}>
          <Show
            when={props.text.body_html.trim() !== ""}
            fallback={
              <div class="gh-written">
                <Markdown text={props.text.markdown ?? ""} done />
              </div>
            }
          >
            <GithubHtml html={props.text.body_html} projectId={props.projectId} />
          </Show>
        </Show>
        <Show when={props.text.around.outside?.hidden.length}>
          <div class="gh-hidden-part">
            <b>Hidden on GitHub's page</b>
            <For each={props.text.around.outside?.hidden}>{(part) => <p>{part}</p>}</For>
          </div>
        </Show>
      </Show>
      <Show when={edit() === undefined && (!isEmpty() || props.empty !== undefined || props.text.around.reactions.length > 0)}>
        <Reactions id={props.text.id} around={props.text.around} tools={props.tools} />
      </Show>
    </>
  );
}
