import { createSignal, type JSX, Show } from "solid-js";
import { Markdown } from "../chat/Markdown";

/** Markdown with Write and Preview, the preview in the chat's own renderer. */
export function MarkdownField(props: {
  label: string;
  value: string;
  onInput(value: string): void;
  readOnly?: boolean;
  placeholder?: string;
  /** The forms' taller, code-set box, as high as its text until the owner drags it to a height. */
  tall?: boolean;
  /** Buttons under the box, as the comment box has. */
  bar?: JSX.Element;
}) {
  const [preview, setPreview] = createSignal(false);
  let box: HTMLTextAreaElement | undefined;
  // What a drag of the corner set, for the next box after a look at the preview.
  let dragged = "";
  return (
    <div class="gh-box" classList={{ "gh-box-tall": props.tall === true }}>
      <div class="gh-write-preview" role="tablist" aria-label={props.label}>
        <button type="button" role="tab" aria-selected={!preview()} onClick={() => setPreview(false)}>
          Write
        </button>
        <button type="button" role="tab" aria-selected={preview()} onClick={() => {
            dragged = box?.style.height ?? dragged;
            setPreview(true);
          }}
        >
          Preview
        </button>
      </div>
      <Show
        when={preview()}
        fallback={
          <textarea
            ref={(made) => {
              box = made;
              made.style.height = dragged;
            }}
            aria-label={props.label}
            placeholder={props.placeholder}
            readOnly={props.readOnly}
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
