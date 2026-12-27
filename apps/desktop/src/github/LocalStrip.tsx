import { createMemo, createSignal, For, onMount, Show } from "solid-js";
import type { GithubSummary } from "../protocol/GithubSummary";
import type { Session } from "../protocol/Session";
import { Icon } from "../ui/Icon";
import { linkedSession, Row } from "./GithubList";
import type { LocalIssues } from "./localIssues";

/** Above the list of a project that got its GitHub remote later: its open issues that are still only on this PC. */
export function LocalStrip(props: {
  local: LocalIssues;
  projectId: string;
  sessions: Session[];
  onOpen(summary: GithubSummary): void;
}) {
  const [shown, setShown] = createSignal(false);
  onMount(() => props.local.store.readOpen(props.projectId, "issue"));
  const issues = createMemo(() => props.local.store.everyOpen(props.projectId, "issue"));
  const posting = () => props.local.posting(props.projectId);
  const post = (numbers: number[]) => void props.local.post(props.projectId, numbers);
  return (
    <Show when={issues().length > 0}>
      <section class="gh-local" aria-label="Issues only on this PC">
        <div class="gh-local-line">
          <Icon name="desktop" />
          <b>{issues().length === 1 ? "1 issue is only on this PC" : `${issues().length} issues are only on this PC`}</b>
          <button type="button" class="gh-pill gh-ghost" aria-expanded={shown()} onClick={() => setShown((on) => !on)}>
            {shown() ? "Hide" : "Show"}
          </button>
          <button
            type="button"
            class="gh-pill"
            disabled={posting() !== undefined}
            onClick={() => post(issues().map((issue) => issue.number).sort((a, b) => a - b))}
          >
            {posting() === undefined ? "Post all" : `Posting #${posting()}…`}
          </button>
        </div>
        <Show when={props.local.problem(props.projectId)}>
          {(problem) => (
            <p class="gh-local-problem" role="alert">
              {problem()}
            </p>
          )}
        </Show>
        <Show when={shown()}>
          <ul class="gh-rows" aria-label="Issues only on this PC">
            <For each={issues()}>
              {(summary) => (
                <Row
                  summary={summary}
                  inSession={linkedSession(summary, props.sessions, props.projectId) !== undefined}
                  onOpen={() => props.onOpen(summary)}
                  onRest={() => props.local.store.fetchAhead(props.projectId, "issue", summary.number, true)}
                  end={
                    <button type="button" class="gh-pill" disabled={posting() !== undefined} onClick={() => post([summary.number])}>
                      {posting() === summary.number ? "Posting…" : "Post to GitHub"}
                    </button>
                  }
                />
              )}
            </For>
          </ul>
        </Show>
      </section>
    </Show>
  );
}
