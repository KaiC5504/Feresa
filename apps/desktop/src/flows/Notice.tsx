import { type Accessor, createSignal, Show } from "solid-js";
import { messageOf } from "../state/app";
import { Icon } from "../ui/Icon";
import { IconButton } from "../ui/IconButton";
import "./flows.css";

/** Runs an action for a click or a shortcut; if it fails, says so in plain words. */
export type Attempt = (failed: string, action: () => Promise<void>) => Promise<void>;

export function createNotice(): {
  message: Accessor<string | undefined>;
  dismiss(): void;
  attempt: Attempt;
  /** Says something that failed out of sight; it stays, beside any other, until dismissed. */
  tell(message: string): void;
} {
  const [told, setTold] = createSignal<string[]>([]);
  const [message, setMessage] = createSignal<string>();
  return {
    message: () => [...told(), message() ?? []].flat().join("\n") || undefined,
    dismiss() {
      setTold([]);
      setMessage(undefined);
    },
    // A web page can cause the same one over and over.
    tell: (what) => setTold((all) => (all.includes(what) ? all : [...all, what])),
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

/** What failed, one line each. */
export function Notice(props: { message?: string; onDismiss(): void }) {
  return (
    <Show when={props.message}>
      <div class="banner banner-failure ui-inline" role="alert">
        <span>{props.message}</span>
        <IconButton unhinted class="banner-close" label="Dismiss" onClick={() => props.onDismiss()}>
          <Icon name="close" small />
        </IconButton>
      </div>
    </Show>
  );
}
