import { createEffect, createMemo, createSignal, For, on, onCleanup, Show, untrack } from "solid-js";
import { useConnection } from "../client/connection";
import { draftsOf } from "../drafts/draftsStore";
import { DraftMark } from "../drafts/icons";
import { createAsk } from "../state/ask";
import { Button } from "../ui/Button";
import { StatusMark } from "../ui/StatusMark";
import { ChatIcon } from "./icons";
import { sameIds } from "./threadStore";
import type { WaitingCard } from "./waitingCards";
import "./WaitingBanner.css";

/** The folding's length, as `.waits-fold` in WaitingBanner.css has it. */
const FOLD_MS = 420;
/** Cards found this soon after a chat opens were waiting already, so the banner is just there. */
const OPENING_MS = 1000;

function wordsFor(cards: WaitingCard[]): string {
  const count = (kind: WaitingCard["kind"]) => cards.filter((card) => card.kind === kind).length;
  const [approvals, drafts, skills, commands] = [count("approval"), count("draft"), count("skill"), count("command")];
  const parts: string[] = [];
  if (approvals > 0) parts.push(`${approvals} ${approvals === 1 ? "step waits" : "steps wait"} for your OK`);
  if (drafts > 0) parts.push(`${drafts} drafted ${drafts === 1 ? "issue" : "issues"} not posted`);
  if (skills > 0) parts.push(`${skills} ${skills === 1 ? "skill" : "skills"} to approve`);
  if (commands > 0) parts.push(`${commands} ${commands === 1 ? "command" : "commands"} to approve`);
  return parts.join(" · ");
}

/** What in the chat still waits for the owner, on top of it: one line that opens to the cards. */
export function WaitingBanner(props: { cards: WaitingCard[]; onGoTo(itemId: string): void }) {
  const openedAt = Date.now();
  const [open, setOpen] = createSignal(false);
  const [rises, setRises] = createSignal(false);
  const [shown, setShown] = createSignal<WaitingCard[]>([]);
  const going = () => props.cards.length === 0;
  createEffect(
    on(
      () => props.cards,
      (cards) => {
        if (cards.length > 0) {
          if (untrack(shown).length === 0) setRises(Date.now() - openedAt > OPENING_MS);
          setShown(cards);
          return;
        }
        // The last ones stay in it while it folds away.
        const timer = setTimeout(() => {
          setShown([]);
          setOpen(false);
        }, FOLD_MS);
        onCleanup(() => clearTimeout(timer));
      },
    ),
  );
  const ids = createMemo(() => shown().map((card) => card.itemId), [], { equals: sameIds });
  const cardOf = (itemId: string) => shown().find((card) => card.itemId === itemId);

  return (
    <Show when={shown().length > 0}>
      <div class="waits-fold calm" classList={{ "waits-gone": going(), "waits-rises": rises() }} inert={going()}>
        <div>
          <section class="waits" classList={{ "waits-open": open() }} aria-label="Waits for you">
            <button
              type="button"
              class="waits-top in-row"
              aria-expanded={open()}
              onClick={() => setOpen((now) => !now)}
            >
              <StatusMark status="needs_you" />
              <span>{wordsFor(shown())}</span>
              <ChatIcon name="chev-d" class="calm" />
            </button>
            <div class="waits-rows calm" inert={!open()}>
              <ul>
                <For each={ids()}>
                  {(itemId) => (
                    <Show when={cardOf(itemId)}>
                      {(card) => <Row card={card()} onGoTo={() => props.onGoTo(itemId)} />}
                    </Show>
                  )}
                </For>
              </ul>
            </div>
          </section>
        </div>
      </div>
    </Show>
  );
}

const marks = { approval: "shield", draft: "doc", skill: "skill", command: "terminal" } as const;

function Row(props: { card: WaitingCard; onGoTo(): void }) {
  const drafts = draftsOf(useConnection());
  const { busy: posting, problem, run } = createAsk();

  return (
    <li class="waits-row">
      <Show when={props.card.kind === "draft"} fallback={<ChatIcon name={marks[props.card.kind]} />}>
        <DraftMark />
      </Show>
      <button type="button" class="waits-name one-line" title={props.card.title} onClick={() => props.onGoTo()}>
        {props.card.title}
      </button>
      <Show
        when={props.card.kind === "draft"}
        fallback={
          <Button kind="ghost" size="sm" onClick={() => props.onGoTo()}>
            Review
          </Button>
        }
      >
        <Button
          kind="ghost"
          size="sm"
          disabled={posting() || drafts.editing(props.card.id)}
          onClick={() => void run(() => drafts.post(props.card.id))}
        >
          {posting() ? "Posting…" : "Post"}
        </Button>
      </Show>
      <Show when={problem()}>{(text) => <p class="waits-problem">{text()}</p>}</Show>
    </li>
  );
}
