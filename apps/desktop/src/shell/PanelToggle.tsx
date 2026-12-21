import { Icon } from "../ui/Icon";
import "./PanelToggle.css";

/** A panel's show-and-hide button: on the panel while it shows, in the tab row while it is hidden. */
export function PanelToggle(props: {
  panel: "sidebar" | "right";
  hidden: boolean;
  onToggle(): void;
  ref?: HTMLButtonElement | ((button: HTMLButtonElement) => void);
}) {
  const verb = () => (props.hidden ? "Show" : "Hide");
  return props.panel === "sidebar" ? (
    <button
      ref={props.ref}
      type="button"
      class="panel-toggle"
      aria-label="Sidebar"
      aria-expanded={!props.hidden}
      aria-keyshortcuts="Control+B"
      title={`${verb()} sidebar`}
      onClick={() => props.onToggle()}
    >
      <Icon name="sidebar" />
    </button>
  ) : (
    <button
      ref={props.ref}
      type="button"
      class="panel-toggle"
      aria-label={`${verb()} right panel`}
      aria-pressed={!props.hidden}
      aria-keyshortcuts="Control+Shift+B"
      title={`${verb()} right panel`}
      onClick={() => props.onToggle()}
    >
      <Icon name="panel" />
    </button>
  );
}
