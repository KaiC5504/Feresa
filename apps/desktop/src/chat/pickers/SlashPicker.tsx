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
  /** Whether Claude has reported its commands, so an empty list means nothing matched. */
  known: boolean;
  onPick(item: Suggestion): void;
  onHover(index: number): void;
}) {
  return (
    <Suggestions
      label="Commands"
      items={props.items}
      active={props.active}
      empty={props.known ? "No commands match." : "Commands appear once Claude starts."}
      onPick={props.onPick}
      onHover={props.onHover}
    />
  );
}
