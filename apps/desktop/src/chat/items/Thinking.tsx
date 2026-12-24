import { createMemo } from "solid-js";
import { clock } from "../clock";
import { ChatIcon } from "../icons";
import { Fold } from "./Fold";
import { bodyOf, foldState, type ItemProps } from "./shared";

export function Thinking(props: ItemProps) {
  const body = bodyOf(props.item, "thinking");
  // The agent thinks until the next thing it does.
  const next = createMemo(() => {
    const ids = props.store.ids();
    const at = ids.lastIndexOf(props.item().id);
    return at === -1 ? undefined : ids[at + 1];
  });
  const label = () => {
    if (body().streaming) return "Thinking…";
    const after = next();
    if (after === undefined || props.store.kindOf(after) === "user_message") return "Thought";
    const ms = props.store.item(after)().at_ms - props.item().at_ms;
    return ms < 1000 ? "Thought" : `Thought for ${clock(ms)}`;
  };
  const open = foldState(props);
  return (
    <Fold
      open={open}
      class="thinking"
      icon={<ChatIcon name="bulb" />}
      label={
        <>
          {label()}
          <span class="thinking-start">{open[0]() ? "" : body().text.trimStart().split("\n")[0]}</span>
        </>
      }
    >
      <p class="thinking-text">{body().text}</p>
    </Fold>
  );
}
