import type { SlashCommand } from "../../protocol/SlashCommand";
import { Suggestions, type Suggestion } from "./Suggestions";

export function slashItems(commands: SlashCommand[], query: string): Suggestion[] {
  const q = query.toLowerCase();
  return commands
    .filter((c) => c.name.toLowerCase().startsWith(q))
    .map((c) => ({ value: c.name, label: `/${c.name}`, detail: c.description }));
}

export function SlashPicker(props: {
  items: Suggestion[];
  active: number;
  onPick(item: Suggestion): void;
  onHover(index: number): void;
}) {
  return (
    <Suggestions
      label="Commands"
      items={props.items}
      active={props.active}
      empty="No commands match."
      onPick={props.onPick}
      onHover={props.onHover}
    />
  );
}
