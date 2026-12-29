import { Icon } from "../ui/Icon";

/** Turns the right panel's cards into the file tree, and back; beside the panel's own button. */
export function FilesToggle(props: { shown: boolean; onToggle(): void }) {
  return (
    <button
      type="button"
      class="icon-button"
      classList={{ "icon-button-on": props.shown }}
      aria-label="Files"
      aria-pressed={props.shown}
      title={props.shown ? "Hide files" : "Files"}
      onClick={() => props.onToggle()}
    >
      <Icon name="tree" />
    </button>
  );
}
