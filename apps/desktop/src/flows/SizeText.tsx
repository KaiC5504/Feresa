import { For, Show } from "solid-js";
import "./SizeText.css";

/** A size, or the word in its place; a blurred number stands there while `text` is undefined. */
export function SizeText(props: { text?: string }) {
  return (
    <span class="size-text" role="img" aria-label={props.text ?? "Counting the size"}>
      <Show when={props.text !== undefined} fallback={<span class="size-text-loading" data-blurred="000 MB" />}>
        <For each={[...props.text!]}>
          {(char, at) => (
            <span class="size-text-char" style={{ "animation-delay": `${at() * 60}ms` }}>
              {char}
            </span>
          )}
        </For>
      </Show>
    </span>
  );
}
