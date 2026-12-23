import "./Pulsar.css";

/** Rings of light spreading from a small star, for what runs. */
export function Pulsar(props: { label?: string }) {
  return (
    <svg
      class="pulsar"
      viewBox="0 0 16 16"
      role={props.label === undefined ? undefined : "img"}
      aria-label={props.label}
      aria-hidden={props.label === undefined ? "true" : undefined}
    >
      <circle cx="8" cy="8" r="2.2" />
      <circle class="pulsar-ring" cx="8" cy="8" r="7" />
      <circle class="pulsar-ring" cx="8" cy="8" r="7" />
    </svg>
  );
}
