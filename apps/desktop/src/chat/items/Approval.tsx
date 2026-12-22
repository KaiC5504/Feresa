import { Show } from "solid-js";
import { useIsHere } from "../../devices/context";
import type { Decision } from "../../protocol/Decision";
import { Button } from "../../ui/Button";
import { Card } from "../../ui/Card";
import { bodyOf, type ItemProps, NOT_ANSWERED, NOT_SENT } from "./shared";

const outcome: Record<Decision, string> = {
  pending: "",
  allowed: "Allowed once",
  allowed_for_session: "Allowed for this session",
  denied: "Denied",
  expired: "No longer needed",
};

export function Approval(props: ItemProps) {
  const body = bodyOf(props.item, "approval");
  const id = props.item().id;
  const [sent, setSent] = props.store.local<Decision | undefined>(id, "sent", undefined);
  const [failed, setFailed] = props.store.local(id, "failed", false);
  const here = useIsHere(props.store);
  const decision = () => (body().state === "pending" ? sent() : body().state);
  const settled = () => {
    const made = decision();
    if (made !== undefined) return outcome[made];
    return here() ? undefined : NOT_ANSWERED;
  };

  const answer = (choice: Decision) => {
    setSent(choice);
    setFailed(false);
    props.store.answerApproval(id, choice).catch(() => {
      setSent(undefined);
      setFailed(true);
    });
  };

  return (
    <Card>
      <div class="ask">
        <p class="ask-title">{body().title}</p>
        <Show when={body().detail}>
          {(detail) => (
            <pre class="ask-detail">
              <code>{detail()}</code>
            </pre>
          )}
        </Show>
        <Show
          when={settled()}
          fallback={
            <>
              <Show when={failed()}>
                <p class="ask-failed">{NOT_SENT}</p>
              </Show>
              <div class="ask-buttons">
                <Button onClick={() => answer("denied")}>Deny</Button>
                <Show when={body().can_allow_for_session}>
                  <Button onClick={() => answer("allowed_for_session")}>Allow for this session</Button>
                </Show>
                <Button kind="primary" onClick={() => answer("allowed")}>
                  Allow once
                </Button>
              </div>
            </>
          }
        >
          {(done) => <p class="ask-outcome">{done()}</p>}
        </Show>
      </div>
    </Card>
  );
}
