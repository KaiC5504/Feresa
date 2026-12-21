import { Suggestions, type Suggestion } from "./Suggestions";

/** A path as written after `@`: in quotes when it has a space, which Claude Code reads as one path. */
export const mentionText = (path: string) => (/\s/.test(path) ? `"${path}"` : path);

export function mentionItems(files: string[]): Suggestion[] {
  return files.map((path) => ({ value: path, label: path }));
}

export function MentionPicker(props: {
  items: Suggestion[];
  active: number;
  onPick(item: Suggestion): void;
  onHover(index: number): void;
}) {
  return (
    <Suggestions
      label="Files"
      items={props.items}
      active={props.active}
      empty="No files match."
      onPick={props.onPick}
      onHover={props.onHover}
    />
  );
}
