import { IconButton } from "../ui/IconButton";

/** Turns the right panel's cards into the file tree, and back; beside the panel's own button. */
export function FilesToggle(props: { shown: boolean; onToggle(): void }) {
  return (
    <IconButton
      class={props.shown ? "icon-button-on" : undefined}
      icon="tree"
      label="Files"
      aria-pressed={props.shown}
      title={props.shown ? "Hide files" : "Files"}
      onClick={() => props.onToggle()}
    />
  );
}
