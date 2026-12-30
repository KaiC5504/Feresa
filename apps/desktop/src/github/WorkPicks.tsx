import { createEffect, createMemo, createSignal, For, type JSX, on, Show } from "solid-js";
import { ClaudeMark } from "../chat/ClaudeMark";
import { count } from "../flows/losses";
import type { GithubLabel } from "../protocol/GithubLabel";
import type { WorkIssue } from "../protocol/WorkIssue";
import type { WorkThrough as Work } from "../protocol/WorkThrough";
import { StatusMark } from "../ui/StatusMark";
import { GhIcon } from "./icons";
import { GhButton, Labels } from "./parts";
import { HOW_MANY, type HowMany, type Picks } from "./workThroughs";

const AT_ONCE = [1, 2, 3];

export function Chip(props: { on: boolean; onPress(): void; children: JSX.Element }) {
  return (
    <button type="button" class="work-chip ui-inline" aria-pressed={props.on} onClick={() => props.onPress()}>
      {props.children}
    </button>
  );
}

export const LabelsOf = (props: { labels: GithubLabel[] }) => (
  <span class="work-labels">
    <Labels labels={props.labels} />
  </span>
);

export function Tick(props: { number: number; on: boolean; onTick(on: boolean): void }) {
  return (
    <button
      type="button"
      role="checkbox"
      class="tick work-tick"
      aria-checked={props.on}
      aria-label={`Work on #${props.number}`}
      onClick={() => props.onTick(!props.on)}
    >
      <GhIcon name="check" />
    </button>
  );
}

export function AtOnce(props: { atOnce: number; onPick(atOnce: number): void }) {
  return (
    <>
      <span class="work-dim">At once</span>
      <div class="work-chips" role="group" aria-label="At once">
        <For each={AT_ONCE}>
          {(count) => (
            <Chip on={props.atOnce === count} onPress={() => props.onPick(count)}>
              {count}
            </Chip>
          )}
        </For>
      </div>
    </>
  );
}

const manyWords = (many: HowMany) => (many === "stop" ? "Until I stop" : many);

export function PickSetUp(props: {
  picks: Picks;
  onPick(change: Partial<Picks>): void;
  starting: boolean;
  onStart(lowToo: boolean): void;
}) {
  const [lowToo, setLowToo] = createSignal(false);
  return (
    <>
      <div class="work-part work-options">
        <span class="work-dim">How many</span>
        <div class="work-chips" role="group" aria-label="How many">
          <For each={HOW_MANY}>
            {(many) => (
              <Chip on={props.picks.howMany === many} onPress={() => props.onPick({ howMany: many })}>
                {manyWords(many)}
              </Chip>
            )}
          </For>
        </div>
        <AtOnce atOnce={props.picks.atOnce} onPick={(atOnce) => props.onPick({ atOnce })} />
        <span class="work-dim">Also</span>
        <div class="work-chips">
          <Chip on={lowToo()} onPress={() => setLowToo((is) => !is)}>
            Rare and low ones
          </Chip>
        </div>
      </div>
      <div class="work-foot ui-row">
        <span class="work-dim">Nothing starts before you have seen the picks</span>
        <GhButton kind="primary" disabled={props.starting} onClick={() => props.onStart(lowToo())}>
          Let Claude pick
        </GhButton>
      </div>
    </>
  );
}

/** The issues that share a session, session by session, in the order they are taken. */
export function sessionsOf(issues: WorkIssue[]) {
  const found = new Map<string, { why?: string; issues: WorkIssue[] }>();
  for (const issue of issues) {
    const key = issue.group === undefined ? `#${issue.link.number}` : `${issue.group.number}`;
    const one = found.get(key) ?? { why: issue.group?.why, issues: [] };
    one.issues.push(issue);
    found.set(key, one);
  }
  return [...found.values()];
}

/** A block for each session, with why its issues go together. `children` draws an issue as a list item. */
export function Blocks(props: { label: string; issues: WorkIssue[]; children(issue: WorkIssue): JSX.Element }) {
  const sessions = createMemo(() => sessionsOf(props.issues));
  return (
    <ul class="work-list work-part work-blocks" aria-label={props.label}>
      <For each={sessions()}>
        {(session, at) => (
          <li class="work-block">
            <div class="work-together">
              <b>Session {at() + 1}</b> {session.why}
            </div>
            <ul aria-label={`Session ${at() + 1}`}>
              <For each={session.issues}>{props.children}</For>
            </ul>
          </li>
        )}
      </For>
    </ul>
  );
}

/** What Claude picks, then what it has picked, until the owner starts it. */
export function Proposed(props: {
  work: Work;
  asking: boolean;
  onPickAgain(without: number[]): void;
  onStart(issues: number[]): void;
  /** Takes it off the page; `toSetUp` when it was stopped while it picked. */
  onDrop(toSetUp: boolean): void;
  onOpenIssue(number: number): void;
}) {
  const pick = () => props.work.pick;
  const [out, setOut] = createSignal<number[]>([]);
  const [before, setBefore] = createSignal<number[]>([]);
  const listed = createMemo(() => `${pick()?.under_way} ${props.work.issues.map((issue) => issue.link.number).join()}`);
  createEffect(on(listed, () => setOut([]), { defer: true }));

  const left = createMemo(() => props.work.issues.filter((issue) => !out().includes(issue.link.number)));
  const again = () => {
    const without = [...new Set([...before(), ...out()])];
    setBefore(without);
    props.onPickAgain(without);
  };
  const tick = (number: number, on: boolean) => setOut((was) => (on ? was.filter((one) => one !== number) : [...was, number]));

  return (
    <Show
      when={!pick()?.under_way}
      fallback={
        <div class="work-line ui-row">
          <StatusMark status="running" label="Under way" />
          <span class="work-title">Claude is picking</span>
          <span class="work-now ui-cut">
            <Show when={pick()?.picked_from}>{(from) => <>Reads {count(from(), "open issue")} and the code they touch</>}</Show>
          </span>
          <span class="gh-space" />
          <GhButton kind="ghost" disabled={props.asking} onClick={() => props.onDrop(true)}>
            Stop
          </GhButton>
        </div>
      }
    >
      <Show
        when={props.work.issues.length > 0}
        fallback={
          <>
            <div class="work-line ui-row">
              <ClaudeMark size={16} />
              <span class="work-title">Claude picked no issues</span>
              <span class="gh-space" />
              <GhButton kind="ghost" disabled={props.asking} onClick={() => props.onDrop(false)}>
                Cancel
              </GhButton>
              <GhButton disabled={props.asking} onClick={again}>
                Try again
              </GhButton>
            </div>
            <Show when={props.work.held}>{(why) => <p class="work-part work-why">{why()}</p>}</Show>
          </>
        }
      >
        <div class="work-line ui-row">
          <ClaudeMark size={16} />
          <span class="work-title">
            Claude picked {props.work.issues.length}
            <Show when={pick()?.picked_from}>{(from) => <> of {from()}</>}</Show>
          </span>
          <span class="work-now ui-cut">
            <Show when={pick()?.left_out}>{(low) => <>{count(low(), "rare or low one")} left out</>}</Show>
          </span>
          <span class="gh-space" />
          <GhButton kind="ghost" disabled={props.asking} onClick={() => props.onDrop(false)}>
            Cancel
          </GhButton>
        </div>
        <Blocks label="Issues Claude picked" issues={props.work.issues}>
          {(issue) => {
            const { number, title } = issue.link;
            const on = () => !out().includes(number);
            return (
              <li class="work-row" classList={{ "work-off": !on() }}>
                <Tick number={number} on={on()} onTick={(is) => tick(number, is)} />
                <span class="gh-mono work-dim">#{number}</span>
                <button type="button" class="work-name ui-cut" onClick={() => props.onOpenIssue(number)}>
                  {title}
                </button>
                <LabelsOf labels={issue.labels} />
                <Show when={issue.why}>{(why) => <span class="work-why">{why()}</span>}</Show>
              </li>
            );
          }}
        </Blocks>
        <div class="work-foot ui-row">
          <span class="work-dim">
            {pick()?.how_many === undefined
              ? "Then picks the next ones itself, until you stop it"
              : "Merges each one by itself once its checks pass"}
          </span>
          <span class="work-buttons">
            <GhButton kind="ghost" disabled={props.asking} onClick={again}>
              Pick again
            </GhButton>
            <GhButton
              kind="primary"
              icon="play"
              disabled={props.asking || left().length === 0}
              onClick={() => props.onStart(left().map((issue) => issue.link.number))}
            >
              Start {count(left().length, "issue")} in {count(sessionsOf(left()).length, "session")}
            </GhButton>
          </span>
        </div>
      </Show>
    </Show>
  );
}
