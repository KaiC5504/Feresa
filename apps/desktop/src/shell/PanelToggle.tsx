import { Icon } from "../ui/Icon";

/** A panel's show-and-hide button: on the panel while it shows, in the tab row while it is hidden. */
export function PanelToggle(props: {
  panel: "sidebar" | "right";
  hidden: boolean;
  onToggle(): void;
  ref?: HTMLButtonElement | ((button: HTMLButtonElement) => void);
}) {
  const sidebar = () => props.panel === "sidebar";
  const does = () => `${props.hidden ? "Show" : "Hide"} ${sidebar() ? "sidebar" : "right panel"}`;
  return (
    <button
      ref={props.ref}
      type="button"
      class="icon-button"
      aria-label={sidebar() ? "Sidebar" : does()}
      aria-expanded={sidebar() ? !props.hidden : undefined}
      aria-pressed={sidebar() ? undefined : !props.hidden}
      aria-keyshortcuts={sidebar() ? "Control+B" : "Control+Shift+B"}
      title={does()}
      onClick={() => props.onToggle()}
    >
      <Icon name={sidebar() ? "sidebar" : "panel"} />
    </button>
  );
}
