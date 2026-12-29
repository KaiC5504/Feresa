import { Show } from "solid-js";
import "./flows.css";

/** "the core did not answer hello" as a sentence: capital first, full stop last. */
function sentence(text: string): string {
  const trimmed = text.trim();
  const capital = trimmed.charAt(0).toUpperCase() + trimmed.slice(1);
  return /[.!?]$/.test(capital) ? capital : `${capital}.`;
}

/**
 * Shown while the connection is not open, with the last failure's reason when there is one. While the
 * connection is closed it promises nothing: it may be waiting to try again, or have stopped for good.
 */
export function ConnectionBanner(props: {
  state: "connecting" | "open" | "closed";
  everOpen: boolean;
  reason?: string;
}) {
  const headline = () => {
    if (props.state === "closed") return "Not connected to Feresa's core";
    return props.everOpen ? "Reconnecting to Feresa's core" : "Connecting to Feresa's core";
  };
  return (
    <Show when={props.state !== "open"}>
      {/* At start the core usually answers within a second, so the first banner waits that long. */}
      <div
        class="banner ui-inline"
        classList={{ "banner-late": !props.everOpen, "banner-long": props.reason !== undefined }}
        role="status"
      >
        <span class="banner-dot" aria-hidden="true" />
        <span>
          <span>{headline()}</span>
          <Show when={props.reason}>{(reason) => <span class="banner-reason">. {sentence(reason())}</span>}</Show>
        </span>
      </div>
    </Show>
  );
}
