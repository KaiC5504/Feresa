import { createEffect, For, type JSX, Match, on, Show, Switch } from "solid-js";
import { useIsHere } from "../../devices/context";
import type { Decision } from "../../protocol/Decision";
import type { HeldCommand } from "../../protocol/HeldCommand";
import { createAsk } from "../../state/ask";
import { Alert } from "../../ui/Alert";
import { Button } from "../../ui/Button";
import { Card } from "../../ui/Card";
import { ClaudeMark } from "../ClaudeMark";
import { ChatIcon } from "../icons";
import { Markdown } from "../Markdown";
import { Opinion } from "../Opinion";
import { bodyOf, type ItemProps, NOT_ANSWERED, NOT_SENT } from "./shared";

type Choice = [choice: Decision, label: string];

/** What the owner chose here, before the core has it. */
const sentOf = (props: ItemProps) => props.store.local<Decision | undefined>(props.item().id, "sent", undefined);

/** How long after the cards moved a click may still be meant for what was there before. */
const MOVED_MS = 400;
/** When a card of this chat last changed its height by itself, which also moves the buttons of those beside it. */
const movedAt = (props: ItemProps) => props.store.local("asks", "moved", Number.NEGATIVE_INFINITY);

/** What Claude asks, with its buttons until it is answered and what came of it after. */
function AskCard(
  props: ItemProps & {
    state: Decision;
    outcomes: Record<Decision, string>;
    send(choice: Decision): Promise<void>;
    children: JSX.Element;
    feedback?: JSX.Element;
    choices: Choice[];
    /** The choice that stands out. */
    strong?: Decision;
  },
) {
  const id = props.item().id;
  const [sent, setSent] = sentOf(props);
  const [moved] = movedAt(props);
  const [failed, setFailed] = props.store.local(id, "failed", false);
  const here = useIsHere(props.store);
  const settled = () => {
    const made = props.state === "pending" ? sent() : props.state;
    if (made !== undefined) return props.outcomes[made];
    return here() ? undefined : NOT_ANSWERED;
  };
  const answer = (choice: Decision) => {
    if (performance.now() - moved() < MOVED_MS) return;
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
                    <Button kind={choice === (props.strong ?? "allowed") ? "primary" : undefined} onClick={() => answer(choice)}>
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
      strong={verdictOf(body().held) === "dont_allow" ? "denied" : undefined}
    >
      <Show
        when={body().held}
        fallback={
          <>
            <p class="ask-title">{body().title}</p>
            <Show when={body().detail}>
              {(detail) => (
                <pre class="ask-detail">
                  <code>{detail()}</code>
                </pre>
              )}
            </Show>
          </>
        }
      >
        {(held) => <Held {...props} held={held()} />}
      </Show>
    </AskCard>
  );
}

const opinionOf = (held?: HeldCommand) => (held?.check.type === "said" ? held.check : undefined);
const verdictOf = (held?: HeldCommand) => opinionOf(held)?.verdict;

/** What a separate Claude makes of a command Feresa held, over the command and why it was held. */
function Held(props: ItemProps & { held: HeldCommand }) {
  const body = bodyOf(props.item, "approval");
  const id = props.item().id;
  const [sent] = sentOf(props);
  const here = useIsHere(props.store);
  const [, setMoved] = movedAt(props);
  const [open, setOpen] = props.store.local(id, "open", false);
  const again = createAsk({
    busy: props.store.local(id, "asking", false),
    problem: props.store.local<string | undefined>(id, "not-asked", undefined),
  });

  const waits = () => body().state === "pending" && sent() === undefined && here();
  const opinion = () => opinionOf(props.held);
  const failed = () => (waits() && props.held.check.type === "failed" ? props.held.check.problem : undefined);
  const tone = () => verdictOf(props.held) ?? (waits() ? props.held.check.type : undefined);
  createEffect(on(() => props.held.check.type, () => setMoved(performance.now()), { defer: true }));

  return (
    <>
      <div class="held-top" classList={{ "held-settled": !waits() }} data-tone={tone()}>
        {/* Always there, as a screen reader announces only what changes inside it. */}
        <div class="held-says" aria-live="polite">
          <Switch>
            <Match when={opinion()}>{(said) => <Opinion opinion={said()} />}</Match>
            <Match when={tone() === "reading"}>
              <p class="held-line ui-row">
                <span class="held-breathes calm">
                  <ClaudeMark />
                </span>
                A separate Claude is reading this command…
              </p>
            </Match>
            <Match when={failed()}>
              {(problem) => (
                <p class="held-line ui-row">
                  <ClaudeMark />
                  <span>Claude could not check this. {problem()}</span>
                </p>
              )}
            </Match>
          </Switch>
        </div>
        <Show when={failed()}>
          <Button size="sm" disabled={again.busy()} onClick={() => void again.run(() => props.store.checkHeld(id))}>
            {again.busy() ? "Asking…" : "Try again"}
          </Button>
          <Alert class="ask-failed held-not-asked" text={again.problem() !== undefined && NOT_SENT} />
        </Show>
      </div>
      <p class="ask-title">{body().title}</p>
      <Show when={opinion()}>
        <button type="button" class="held-fold in-row" aria-expanded={open()} onClick={() => setOpen((now) => !now)}>
          <ChatIcon name="chevron" class="fold-chevron" />
          The command, and why Feresa held it
        </button>
      </Show>
      <Show when={opinion() === undefined || open()}>
        <HeldDetail why={props.held.why} detail={body().detail ?? ""} onTouch={() => setOpen(true)} />
      </Show>
    </>
  );
}

const RISKY = "The risky part: ";

/** `onTouch`: the owner is at the command, so it must not fold away under them. */
function HeldDetail(props: { why: string; detail: string; onTouch(): void }) {
  const lines = () => props.why.split("\n");
  const reasons = () =>
    lines()
      .filter((line) => !line.startsWith(RISKY))
      .join("\n")
      .split(/\n{2,}/)
      .map((reason) => reason.trim())
      .filter(Boolean);
  const command = () => (props.detail.startsWith(`${props.why}\n\n`) ? props.detail.slice(props.why.length + 2) : props.detail);
  const parts = () => lines().flatMap((line) => (line.startsWith(RISKY) ? [line.slice(RISKY.length)] : []));
  const isAll = () => parts().length === 1 && parts()[0] === command().trim();
  return (
    <>
      <For each={reasons()}>{(reason) => <p class="held-why">{reason}</p>}</For>
      <pre class="ask-detail" onScroll={props.onTouch} onPointerDown={props.onTouch} onFocusIn={props.onTouch}>
        <code>
          <Show when={parts().length > 0}>
            <span class="sr-only">{RISKY}</span>
            <span class="held-risky">{parts().join("\n")}</span>
            {isAll() ? "" : "\n\n"}
          </Show>
          {isAll() ? "" : command()}
        </code>
      </pre>
    </>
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
