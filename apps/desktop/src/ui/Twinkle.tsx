import "./Twinkle.css";

/** One step of the twinkle, in ms: 26 for each half of its 2.6 s. */
const STEP = 50;

/**
 * Moves the star's steps onto the same moments as every other star's, so that the window is drawn once for all of
 * them. Each keeps its own place in the twinkle.
 */
async function fallIn(star: HTMLElement) {
  for (const animation of star.getAnimations()) {
    // Cancelled while it was still starting, when the star is gone again.
    const started = await animation.ready.catch(() => undefined);
    const at = started?.startTime;
    // Never forward: a start still to come fires `animationend`, which the mark takes for the end of its easing in.
    if (typeof at === "number") animation.startTime = Math.floor(at / STEP) * STEP;
  }
}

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
