import { createSignal, type JSX, Show } from "solid-js";
import { Markdown } from "../chat/Markdown";

/** Markdown with Write and Preview, the preview in the chat's own renderer. */
export function MarkdownField(props: {
  label: string;
  value: string;
  onInput(value: string): void;
  placeholder?: string;
  /** The forms' taller, code-set box. */
  tall?: boolean;
  /** Buttons under the box, as the comment box has. */
  bar?: JSX.Element;
}) {
  const [preview, setPreview] = createSignal(false);
  return (
    <div class="gh-box" classList={{ "gh-box-tall": props.tall === true }}>
      <div class="gh-write-preview" role="tablist" aria-label={props.label}>
        <button type="button" role="tab" aria-selected={!preview()} onClick={() => setPreview(false)}>
          Write
        </button>
        <button type="button" role="tab" aria-selected={preview()} onClick={() => setPreview(true)}>
          Preview
        </button>
      </div>
      <Show
        when={preview()}
        fallback={
          <textarea
            aria-label={props.label}
            placeholder={props.placeholder}
            value={props.value}
            onInput={(event) => props.onInput(event.currentTarget.value)}
          />
        }
      >
        <div class="gh-preview">
          <Show when={props.value.trim() !== ""} fallback={<p class="gh-empty-body">Nothing to preview</p>}>
            <Markdown text={props.value} />
          </Show>
        </div>
      </Show>
      <Show when={props.bar}>
        <div class="gh-box-bar">{props.bar}</div>
      </Show>
    </div>
  );
}
