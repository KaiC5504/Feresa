import { type Accessor, createSignal, Show } from "solid-js";
import { messageOf } from "../state/app";
import { Icon } from "../ui/Icon";
import "./flows.css";

/** Runs an action for a click or a shortcut; if it fails, says so in plain words. */
export type Attempt = (failed: string, action: () => Promise<void>) => Promise<void>;

export function createNotice(): {
  message: Accessor<string | undefined>;
  dismiss(): void;
  attempt: Attempt;
  /** Says something that failed out of sight. */
  tell(message: string): void;
} {
  const [message, setMessage] = createSignal<string>();
  return {
    message,
    dismiss: () => setMessage(undefined),
    tell: setMessage,
    async attempt(failed, action) {
      setMessage(undefined);
      try {
        await action();
      } catch (error) {
        setMessage(`${failed} ${messageOf(error)}`);
      }
    },
  };
}

/** A failed action's message, until it is dismissed or the next action starts. */
export function Notice(props: { message?: string; onDismiss(): void }) {
  return (
    <Show when={props.message}>
      <div class="banner banner-failure" role="alert">
        <span>{props.message}</span>
        <button type="button" class="banner-close" aria-label="Dismiss" onClick={() => props.onDismiss()}>
          <Icon name="close" small />
        </button>
      </div>
    </Show>
  );
}
