import { Index } from "solid-js";
import type { TodoStatus } from "../../protocol/TodoStatus";
import { PlanMark } from "../../ui/PlanMark";
import { bodyOf, type ItemProps } from "./shared";

const labels: Record<TodoStatus, string> = { pending: "To do", in_progress: "In progress", done: "Done" };

export function Todo(props: ItemProps) {
  const body = bodyOf(props.item, "todo");
  return (
    <ul class="todo in-stack" aria-label="Tasks">
      <Index each={body().entries}>
        {(entry) => (
          <li class="todo-entry in-row" data-status={entry().status}>
            <PlanMark status={entry().status} />
            <span class="sr-only">{labels[entry().status]}: </span>
            <span class="todo-text">{entry().text}</span>
          </li>
        )}
      </Index>
    </ul>
  );
}
