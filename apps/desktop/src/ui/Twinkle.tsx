import { fallIn } from "./fallIn";
import "./Twinkle.css";

/**
 * A star that twinkles in a 16 box, about `centre`. It is an element of its own over the mark's drawing: a part inside
 * an SVG has the page drawn again for each of its frames, while the compositor moves this one alone.
 */
export function Twinkle(props: { d: string; centre?: string; late?: boolean }) {
  return (
    <span
      class="twinkle"
      classList={{ "twinkle-late": props.late }}
      style={{ "transform-origin": props.centre }}
      onAnimationStart={(event) => void fallIn(event.currentTarget)}
    >
      <svg viewBox="0 0 16 16" aria-hidden="true">
        <path d={props.d} />
      </svg>
    </span>
  );
}
