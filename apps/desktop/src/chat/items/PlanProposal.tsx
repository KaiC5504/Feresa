import { Show } from "solid-js";
import { useIsHere } from "../../devices/context";
import { Button } from "../../ui/Button";
import { Card } from "../../ui/Card";
import { Markdown } from "../Markdown";
import { bodyOf, type ItemProps, NOT_ANSWERED, NOT_SENT } from "./shared";

const outcomes = { approved: "Approved", kept: "Kept planning", expired: "No longer needed" };

export function PlanProposal(props: ItemProps) {
  const body = bodyOf(props.item, "plan_proposal");
  const id = props.item().id;
  const [feedback, setFeedback] = props.store.local(id, "feedback", "");
  const [sent, setSent] = props.store.local<"approved" | "kept" | undefined>(id, "sent", undefined);
  const [failed, setFailed] = props.store.local(id, "failed", false);
  const outcome = () => {
    const state = body().state;
    if (state === "pending") return sent();
    if (state === "expired") return "expired";
    return state === "denied" ? "kept" : "approved";
  };

  const here = useIsHere(props.store);
  const settled = () => {
    const made = outcome();
    if (made !== undefined) return outcomes[made];
    return here() ? undefined : NOT_ANSWERED;
  };

  const answer = (approve: boolean) => {
    const text = feedback().trim();
    setSent(approve ? "approved" : "kept");
    setFailed(false);
    props.store.answerPlan(id, approve, approve || text === "" ? undefined : text).catch(() => {
      setSent(undefined);
      setFailed(true);
    });
  };

  return (
    <Card>
      <div class="ask">
        <p class="ask-header">Plan</p>
        <Markdown text={body().markdown} done />
        <Show
          when={settled()}
          fallback={
            <>
              <textarea
                class="dialog-input ask-feedback"
                aria-label="Feedback"
                placeholder="What should change?"
                rows={2}
                value={feedback()}
                onInput={(event) => setFeedback(event.currentTarget.value)}
              />
              <Show when={failed()}>
                <p class="ask-failed">{NOT_SENT}</p>
              </Show>
              <div class="ask-buttons">
                <Button kind="primary" onClick={() => answer(true)}>
                  Approve
                </Button>
                <Button onClick={() => answer(false)}>Keep planning</Button>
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
