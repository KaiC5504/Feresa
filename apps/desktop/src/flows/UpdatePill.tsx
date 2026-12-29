import type { JSX } from "solid-js";
import { Portal } from "solid-js/web";
import type { Holding } from "../state/update";
import type { PillPlace } from "./pillPlace";
import "./UpdatePill.css";

/** What the update the owner pressed waits for, as the pill says it. */
export function waitsUntil({ page, title, why }: Holding): string {
  switch (why) {
    case "claude":
      return `Update waits until Claude is done in “${title}”`;
    case "playing":
      return `Update waits until “${title}” stops playing`;
    case "downloading":
      return page === undefined ? `Update waits for the download of ${title}` : `Update waits for the download from “${title}”`;
    case "popup":
      return `Update waits until “${title}” closes`;
    case "typed":
      return `Update waits for what is typed in “${title}”`;
    case "answers":
      return `Update waits until “${title}” answers`;
    case "unsaved":
      return `Update waits until “${title}” is saved`;
    case "running":
      return `Update waits until ${title} is shut down`;
  }
}

/** Over the content, at `.app-float`, until the owner drags it to a place of its own. */
export function UpdatePill(props: { at: PillPlace; children: JSX.Element }) {
  const tracks = () => {
    const place = props.at.place();
    if (place === undefined) return {};
    const { side, x, end, y } = place;
    const [column, row] = [`minmax(0, ${x}px)`, `minmax(0, ${y}px)`];
    return {
      "grid-template-columns": side === "left" ? `${column} max-content minmax(0, 1fr)` : `minmax(0, 1fr) max-content ${column}`,
      "grid-template-rows": end === "top" ? `${row} max-content minmax(0, 1fr)` : `minmax(0, 1fr) max-content ${row}`,
    };
  };
  return (
    <Portal>
      <div class="app-update-room" classList={{ "is-placed": props.at.place() !== undefined }} style={tracks()}>
        <div
          class="banner app-update ui-inline"
          classList={{ "is-held": props.at.held() }}
          role="status"
          title="Drag to move, right-click to put back"
          ref={(pill) => pill.addEventListener("click", props.at.takesClick, true)}
          {...props.at.handlers}
        >
          {props.children}
        </div>
      </div>
    </Portal>
  );
}
