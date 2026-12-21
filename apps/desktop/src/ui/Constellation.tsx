import { For } from "solid-js";

type Point = [number, number];

/** A few stars joined by faint lines, drawn at its own size; the stars around it come from the page. */
export function Constellation(props: { class: string; width: number; height: number; points: Point[]; links: [number, number][] }) {
  const segments = () => props.links.map(([a, b]) => [props.points[a]!, props.points[b]!] as const);
  return (
    <svg
      class={props.class}
      width={props.width}
      height={props.height}
      viewBox={`0 0 ${props.width} ${props.height}`}
      aria-hidden="true"
    >
      <g stroke="#fff" stroke-opacity="0.3" stroke-width="0.8">
        <For each={segments()}>{([[x1, y1], [x2, y2]]) => <line x1={x1} y1={y1} x2={x2} y2={y2} />}</For>
      </g>
      <For each={props.points}>
        {([x, y]) => (
          <>
            <circle cx={x} cy={y} r="3.5" fill="#fff" fill-opacity="0.12" />
            <circle cx={x} cy={y} r="1.4" fill="#fff" fill-opacity="0.9" />
          </>
        )}
      </For>
    </svg>
  );
}
