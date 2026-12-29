import { type JSX, Show } from "solid-js";
import { RpcFailure } from "../client/connection";
import { messageOf } from "../state/app";
import { Button } from "../ui/Button";
import "./drafts.css";

/** What is known of something Claude proposed. */
export type Entry<T> =
  | { state: "loading" }
  | { state: "ready"; value: T }
  | { state: "gone" }
  | { state: "failed"; message: string };

/** What an entry is when reading it failed. */
export const unread = (error: unknown): Entry<never> =>
  error instanceof RpcFailure && error.code === "not_found" ? { state: "gone" } : { state: "failed", message: messageOf(error) };

/** A card with nothing to open or press; `off` greys its title. */
export function QuietCard(props: { mark: JSX.Element; title: string; off?: boolean; end?: JSX.Element; children: JSX.Element }) {
  return (
    <div class="draft-card" classList={{ "draft-discarded": props.off }}>
      <div class="draft-head">
        {props.mark}
        <span class="draft-title">{props.title}</span>
        <Show when={props.end}>
          <span class="draft-acts">{props.end}</span>
        </Show>
        <span class="draft-meta">{props.children}</span>
      </div>
    </div>
  );
}

/** The card of something Claude proposed, or a quiet one while there is nothing of it to show. */
export function ProposalCard<T>(props: {
  mark: JSX.Element;
  title: string;
  kind: string;
  /** Absent until the call that proposes it has answered, for which `unmade` stands. */
  entry?: Entry<T>;
  unmade: string;
  gone: string;
  onRetry(): void;
  children(value: () => T): JSX.Element;
}) {
  const failed = () => (props.entry?.state === "failed" ? props.entry.message : "");
  const words = () => (props.entry === undefined ? props.unmade : props.entry.state === "gone" ? props.gone : failed());
  return (
    <Show
      when={props.entry?.state === "ready" && props.entry.value}
      fallback={
        <QuietCard
          mark={props.mark}
          title={props.title}
          end={
            failed() && (
              <Button size="sm" onClick={props.onRetry}>
                Retry
              </Button>
            )
          }
        >
          {words() || <span class="draft-kind">{props.kind}</span>}
        </QuietCard>
      }
    >
      {props.children}
    </Show>
  );
}
