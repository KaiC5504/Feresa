import { createSignal, type JSX, onMount, Show } from "solid-js";
import { Markdown } from "../chat/Markdown";

/** Puts the owner at the end of the text, also from the preview. */
export type FieldHandle = { focus(): void };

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
  onReady?(field: FieldHandle): void;
  onKeyDown?(event: KeyboardEvent): void;
}) {
  const [preview, setPreview] = createSignal(false);
  let box: HTMLTextAreaElement | undefined;
  // What a drag of the corner set, for the next box after a look at the preview.
  let dragged = "";
  onMount(() =>
    props.onReady?.({
      focus() {
        setPreview(false);
        if (box === undefined) return;
        box.focus();
        box.setSelectionRange(box.value.length, box.value.length);
        box.scrollIntoView?.({ block: "center" });
      },
    }),
  );
  return (
    <div class="gh-box" classList={{ "gh-box-tall": props.tall === true }} onKeyDown={(event) => props.onKeyDown?.(event)}>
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
        <div class="gh-box-bar ui-row">{props.bar}</div>
      </Show>
    </div>
  );
}
