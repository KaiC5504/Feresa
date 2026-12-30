import { For, Show } from "solid-js";
import { fallIn } from "../ui/fallIn";
import "./SizeText.css";

/** Where the sweep's gradient is at each place, in %: 1.6 s in steps of 50 ms. */
const PLACES = Array.from({ length: 32 }, (_, i) => 100 - (100 * (i + 0.5)) / 32);

/**
 * A blurred number with a light sweeping over it. It is a strip of the light's places that steps past a window: the
 * compositor moves that alone, while a gradient moved under the text has the page drawn again for each frame.
 */
function Loading() {
  return (
    <span class="size-text-loading">
      <span class="size-text-window">
        <span class="size-text-places" onAnimationStart={(event) => void fallIn(event.currentTarget)}>
          {PLACES.map((sweep) => (
            <span class="size-text-place" style={{ "--sweep": `${sweep}%` }} />
          ))}
        </span>
      </span>
    </span>
  );
}

/** A size, or the word in its place; a blurred number stands there while `text` is undefined. */
export function SizeText(props: { text?: string }) {
  return (
    <span class="size-text" role="img" aria-label={props.text ?? "Counting the size"}>
      <Show when={props.text !== undefined} fallback={<Loading />}>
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
