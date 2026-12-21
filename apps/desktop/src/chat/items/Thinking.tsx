import { ChatIcon } from "../icons";
import { Fold } from "./Fold";
import { bodyOf, foldState, type ItemProps } from "./shared";

export function Thinking(props: ItemProps) {
  const body = bodyOf(props.item, "thinking");
  return (
    <Fold open={foldState(props)} class="thinking" icon={<ChatIcon name="bulb" />} label={body().streaming ? "Thinking…" : "Thinking"}>
      <p class="thinking-text">{body().text}</p>
    </Fold>
  );
}
