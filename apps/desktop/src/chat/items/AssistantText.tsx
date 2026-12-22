import { Markdown } from "../Markdown";
import { bodyOf, type ItemProps } from "./shared";

export function AssistantText(props: ItemProps) {
  const body = bodyOf(props.item, "assistant_text");
  return (
    <div class="assistant">
      <Markdown text={body().text} done={!body().streaming} />
    </div>
  );
}
