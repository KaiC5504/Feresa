import { createUniqueId, For, Show } from "solid-js";
import { seeded } from "../styles/stars";

const TILE_W = 280;
const HEIGHT = 132;

const stars = (() => {
  const next = seeded(23);
  return Array.from({ length: 26 }, () => ({
    x: next() * TILE_W,
    y: next() * 110,
    r: 0.35 + next() * 0.5,
    opacity: 0.25 + next() * 0.65,
  }));
})();

// Across in percent, so the shape spans any sidebar width; down in pixels, so it keeps its height.
// It begins after the logo, whose gaps would show a star behind it.
const nodes: [number, number][] = [
  [20.7, 22], [34.3, 40], [45.7, 28], [60.7, 52], [76.4, 30], [90, 46], [82.9, 82], [64.3, 94],
];
const links = [[0, 1], [1, 2], [2, 3], [3, 4], [4, 5], [5, 6], [6, 7], [7, 3]].map(
  ([from, to]) => [nodes[from!]!, nodes[to!]!] as const,
);

/**
 * The constellation behind the top of the sidebar, fading into it. Each time `shots` goes up, a
 * shooting star crosses it once.
 */
export function SidebarSky(props: { shots: number }) {
  const id = createUniqueId();
  return (
    <>
      <svg class="sidebar-sky motion-piece" width="100%" height={HEIGHT} aria-hidden="true">
        <defs>
          <pattern id={`${id}-stars`} width={TILE_W} height={HEIGHT} patternUnits="userSpaceOnUse">
            <For each={stars}>{(s) => <circle cx={s.x} cy={s.y} r={s.r} fill="#fff" fill-opacity={s.opacity} />}</For>
          </pattern>
          <linearGradient id={`${id}-fade`} x1="0" y1="0" x2="0" y2="1">
            <stop offset="0.5" stop-color="#fff" />
            <stop offset="1" stop-color="#fff" stop-opacity="0" />
          </linearGradient>
          <mask id={`${id}-mask`}>
            <rect width="100%" height="100%" fill={`url(#${id}-fade)`} />
          </mask>
        </defs>
        <g mask={`url(#${id}-mask)`}>
          <rect width="100%" height="100%" fill={`url(#${id}-stars)`} />
          <g stroke="#fff" stroke-opacity="0.38" stroke-width="0.8">
            <For each={links}>
              {([[x1, y1], [x2, y2]]) => <line x1={`${x1}%`} y1={y1} x2={`${x2}%`} y2={y2} />}
            </For>
          </g>
          <For each={nodes}>
            {([x, y]) => (
              <>
                <circle cx={`${x}%`} cy={y} r="4" fill="#fff" fill-opacity="0.15" />
                <circle cx={`${x}%`} cy={y} r="1.7" fill="#fff" />
              </>
            )}
          </For>
        </g>
      </svg>
      {/* Keyed, so each new shot is a new element and its animation starts over. */}
      <Show when={props.shots} keyed>
        {(shot) => <span class="sidebar-shoot" data-shot={shot} aria-hidden="true" />}
      </Show>
    </>
  );
}
