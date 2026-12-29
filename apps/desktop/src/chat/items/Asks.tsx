import { For, type JSX, Show } from "solid-js";
import { useIsHere } from "../../devices/context";
import type { Decision } from "../../protocol/Decision";
import { Button } from "../../ui/Button";
import { Card } from "../../ui/Card";
import { Markdown } from "../Markdown";
import { bodyOf, type ItemProps, NOT_ANSWERED, NOT_SENT } from "./shared";

type Choice = [choice: Decision, label: string];

/** What Claude asks, with its buttons until it is answered and what came of it after. */
function AskCard(
  props: ItemProps & {
    state: Decision;
    outcomes: Record<Decision, string>;
    send(choice: Decision): Promise<void>;
    children: JSX.Element;
    feedback?: JSX.Element;
    choices: Choice[];
  },
) {
  const id = props.item().id;
  const [sent, setSent] = props.store.local<Decision | undefined>(id, "sent", undefined);
  const [failed, setFailed] = props.store.local(id, "failed", false);
  const here = useIsHere(props.store);
  const settled = () => {
    const made = props.state === "pending" ? sent() : props.state;
    if (made !== undefined) return props.outcomes[made];
    return here() ? undefined : NOT_ANSWERED;
  };
  const answer = (choice: Decision) => {
    setSent(choice);
    setFailed(false);
    props.send(choice).catch(() => {
      setSent(undefined);
      setFailed(true);
    });
  };
  return (
    <Card>
      <div class="ask in-stack">
        {props.children}
        <Show
          when={settled()}
          fallback={
            <>
              {props.feedback}
              <Show when={failed()}>
                <p class="ask-failed">{NOT_SENT}</p>
              </Show>
              <div class="ask-buttons">
                <For each={props.choices}>
                  {([choice, label]) => (
                    <Button kind={choice === "allowed" ? "primary" : undefined} onClick={() => answer(choice)}>
                      {label}
                    </Button>
                  )}
                </For>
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

const approvals: Record<Decision, string> = {
  pending: "",
  allowed: "Allowed once",
  allowed_for_session: "Allowed for this session",
  denied: "Denied",
  expired: "No longer needed",
};

const deny: Choice = ["denied", "Deny"];
const allowForSession: Choice = ["allowed_for_session", "Allow for this session"];
const allowOnce: Choice = ["allowed", "Allow once"];

export function Approval(props: ItemProps) {
  const body = bodyOf(props.item, "approval");
  return (
    <AskCard
      {...props}
      state={body().state}
      outcomes={approvals}
      send={(choice) => props.store.answerApproval(props.item().id, choice)}
      choices={body().can_allow_for_session ? [deny, allowForSession, allowOnce] : [deny, allowOnce]}
    >
      <p class="ask-title">{body().title}</p>
      <Show when={body().detail}>
        {(detail) => (
          <pre class="ask-detail">
            <code>{detail()}</code>
          </pre>
        )}
      </Show>
    </AskCard>
  );
}

const plans = { ...approvals, allowed: "Approved", allowed_for_session: "Approved", denied: "Kept planning" };
const planChoices: Choice[] = [
  ["allowed", "Approve"],
  ["denied", "Keep planning"],
];

export function PlanProposal(props: ItemProps) {
  const body = bodyOf(props.item, "plan_proposal");
  const [feedback, setFeedback] = props.store.local(props.item().id, "feedback", "");
  const send = (choice: Decision) => {
    const approve = choice === "allowed";
    return props.store.answerPlan(props.item().id, approve, approve ? undefined : feedback().trim() || undefined);
  };
  return (
    <AskCard
      {...props}
      state={body().state}
      outcomes={plans}
      send={send}
      feedback={
        <textarea
          class="dialog-input ask-feedback"
          aria-label="Feedback"
          placeholder="What should change?"
          rows={2}
          value={feedback()}
          onInput={(event) => setFeedback(event.currentTarget.value)}
        />
      }
      choices={planChoices}
    >
      <p class="ask-header caps">Plan</p>
      <Markdown text={body().markdown} done />
    </AskCard>
  );
}
