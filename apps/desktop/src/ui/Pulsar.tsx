import { fallIn } from "./fallIn";
import "./Pulsar.css";

/** Each an element of its own over the star, for the reason `Twinkle` is. */
function Ring(props: { late?: boolean }) {
  return (
    <span
      class="pulsar-ring"
      classList={{ "pulsar-late": props.late }}
      onAnimationStart={(event) => void fallIn(event.currentTarget)}
    >
      <svg viewBox="0 0 16 16" aria-hidden="true">
        <circle cx="8" cy="8" r="7" />
      </svg>
    </span>
  );
}

/** Rings of light spreading from a small star, for what runs. */
export function Pulsar(props: { label?: string }) {
  return (
    <span
      class="pulsar"
      role={props.label === undefined ? undefined : "img"}
      aria-label={props.label}
      aria-hidden={props.label === undefined ? "true" : undefined}
    >
      <svg viewBox="0 0 16 16" aria-hidden="true">
        <circle cx="8" cy="8" r="2.2" />
      </svg>
      <Ring />
      <Ring late />
    </span>
  );
}
