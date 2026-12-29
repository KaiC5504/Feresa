import type { JSX } from "solid-js";
import { Icon, type IconName } from "../ui/Icon";
import "./TitleBar.css";
import { useWindow } from "./window";

const WindowButton = (props: { label: string; icon: IconName; onClick(): void }) => (
  <button type="button" class="icon-button titlebar-button" aria-label={props.label} onClick={() => props.onClick()}>
    <Icon name={props.icon} />
  </button>
);

export function TitleBar(props: { children?: JSX.Element }) {
  const window = useWindow();
  return (
    <div class="titlebar ui-row" data-drag-region>
      {props.children}
      <WindowButton label="Minimise" icon="minimize" onClick={() => window.minimize()} />
      <WindowButton
        label={window.isMaximized() ? "Restore" : "Maximise"}
        icon={window.isMaximized() ? "restore" : "maximize"}
        onClick={() => window.toggleMaximize()}
      />
      <WindowButton label="Close window" icon="close" onClick={() => window.close()} />
    </div>
  );
}
