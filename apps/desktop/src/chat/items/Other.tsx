import { ChatIcon } from "../icons";
import { Fold } from "./Fold";
import { foldState, type ItemProps } from "./shared";

/** An item of a kind newer than this version; `other` items have no row at all. */
export function Other(props: ItemProps) {
  const body = () => props.item().body as { type: string };
  return (
    <Fold
      open={foldState(props)}
      class="other"
      icon={<ChatIcon name="box" />}
      label="Something Feresa does not show yet"
      end={<code>{body().type}</code>}
    >
      <pre class="step-output">{JSON.stringify(body(), null, 2)}</pre>
    </Fold>
  );
}
