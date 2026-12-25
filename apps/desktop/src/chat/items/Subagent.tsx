import { For, Show } from "solid-js";
import { ChatIcon } from "../icons";
import { heldReason } from "../runs";
import { Fold } from "./Fold";
import { ItemView } from "./ItemView";
import { bodyOf, foldState, type ItemProps, shownStatus, stepStatusText } from "./shared";

export function Subagent(props: ItemProps) {
  const body = bodyOf(props.item, "subagent");
  const children = () => props.store.children(props.item().id)();
  const inBackground = () => body().background === true && body().status === "running";
  return (
    <Fold
      open={foldState(props)}
      class="subagent"
      icon={<ChatIcon name="agents" />}
      label={body().label}
      end={
        inBackground() ? (
          <span class="step-status">In background</span>
        ) : (
          <span class={`step-status step-${shownStatus(body())}`}>{stepStatusText[shownStatus(body())]}</span>
        )
      }
    >
      <div class="subagent-body">
        <p class="subagent-prompt">{body().prompt}</p>
        <For each={children()}>
          {(id) => (
            <div class="subagent-child" data-item-id={id}>
              <ItemView id={id} store={props.store} />
            </div>
          )}
        </For>
        <Show when={body().summary}>
          <p class="subagent-summary">{heldReason(body()) ?? body().summary}</p>
        </Show>
      </div>
    </Fold>
  );
}
