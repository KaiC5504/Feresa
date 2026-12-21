import type { JSX } from "solid-js";
import { Icon } from "../ui/Icon";
import "./TitleBar.css";
import { useWindow } from "./window";

export function TitleBar(props: { children?: JSX.Element }) {
  const window = useWindow();
  return (
    <div class="titlebar" data-drag-region>
      {props.children}
      <button type="button" class="titlebar-button" aria-label="Minimise" onClick={() => window.minimize()}>
        <Icon name="minimize" />
      </button>
      <button
        type="button"
        class="titlebar-button"
        aria-label={window.isMaximized() ? "Restore" : "Maximise"}
        onClick={() => window.toggleMaximize()}
      >
        <Icon name={window.isMaximized() ? "restore" : "maximize"} />
      </button>
      <button type="button" class="titlebar-button" aria-label="Close window" onClick={() => window.close()}>
        <Icon name="close" />
      </button>
    </div>
  );
}
