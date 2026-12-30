import { Match, Show, Switch } from "solid-js";
import type { DeviceKind } from "../protocol/DeviceKind";
import "./devices.css";

export type Drawing = DeviceKind | "mac_mini" | "phone";

/** A Mac mini only says it is a desktop, but its own name for itself has the words in it. */
export const drawingOf = (kind: DeviceKind, name: string): Drawing =>
  kind === "desktop" && /\bmac[\s-]?mini\b/i.test(name) ? "mac_mini" : kind;

/** Where the stars stand on each screen; those of a Mac mini, which has none, stand over it. */
const STARS: Record<Drawing, string> = {
  desktop: "translate(0 -8)",
  laptop: "translate(0 -2)",
  phone: "scale(0.6)",
  mac_mini: "translate(0 -22)",
};

/** A device in outline, with a constellation on its screen while it is on. */
export function DeviceDrawing(props: { drawing: Drawing; on: boolean }) {
  return (
    <svg class="device-drawing" data-on={props.on ? "" : undefined} data-drawing={props.drawing} viewBox="-70 -46 140 92" aria-hidden="true">
      <Switch>
        <Match when={props.drawing === "desktop"}>
          <rect x="-58" y="-42" width="116" height="68" rx="5" />
          <path d="M0 26V41M-18 41H18" />
        </Match>
        <Match when={props.drawing === "laptop"}>
          <rect x="-50" y="-34" width="100" height="64" rx="5" />
          <path d="M-62 38H62" />
        </Match>
        <Match when={props.drawing === "phone"}>
          <rect x="-20" y="-42" width="40" height="84" rx="8" />
          <path d="M-5 37H5" />
        </Match>
        <Match when={props.drawing === "mac_mini"}>
          <rect x="-46" y="0" width="92" height="36" rx="9" />
          <path d="M-30 41H30M-33 15V21M-25 15V21" />
          <circle cx="33" cy="18" r="1.6" />
        </Match>
      </Switch>
      <Show when={props.on}>
        <g class="device-stars" transform={STARS[props.drawing]}>
          <path d="M-24 8L-6 -8L10 2L26 -10" />
          <circle cx="-24" cy="8" r="1.3" />
          <circle cx="-6" cy="-8" r="1.8" />
          <circle cx="10" cy="2" r="1.1" />
          <circle cx="26" cy="-10" r="1.6" />
        </g>
      </Show>
    </svg>
  );
}
