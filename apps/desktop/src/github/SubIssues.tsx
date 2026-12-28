import { createSignal, Show } from "solid-js";
import { openLink } from "../chat/links";
import { type Point, pointAt } from "../flows/Menu";
import type { GithubIssue } from "../protocol/GithubIssue";
import type { GithubLink } from "../protocol/GithubLink";
import { stateMark } from "./format";
import { GhIcon } from "./icons";
import { IssuePicker } from "./IssuePicker";
import { createAsk, type ItemTools } from "./itemTools";
import { refIn, sameRepository } from "./links";
import { Each } from "./parts";
import type { GithubStore } from "./store";

/** Opens an issue another one names: here, or on github.com when it is in another repository. */
export function openNamed(link: GithubLink, here: { url: string }, open: (link: GithubLink) => void) {
  if (sameRepository(link, here)) open(link);
  else openLink(link.url);
}

/** Adding and taking out sub-issues, for the card and the side column of one issue's page. */
export function createSubIssues(tools: ItemTools) {
  const [at, setAt] = createSignal<Point>();
  const ask = createAsk();
  return {
    at,
    setAt,
    problem: ask.problem,
    put: (number: number, on: boolean) => void ask.run(() => tools.change({ type: "sub_issue", number, on })),
  };
}
export type SubIssueTools = ReturnType<typeof createSubIssues>;

export function SubIssuePicker(props: { store: GithubStore; projectId: string; issue: GithubIssue; subs: SubIssueTools; onNew(): void }) {
  const here = () => props.issue.summary;
  const taken = () => [...props.issue.sub_issues, ...(props.issue.parent === undefined ? [] : [props.issue.parent])];
  const more = [{ label: "New sub-issue", icon: () => <GhIcon name="plus" />, onSelect: () => props.onNew() }];
  return (
    <Show when={props.subs.at()}>
      {(point) => (
        <IssuePicker
          store={props.store}
          projectId={props.projectId}
          at={point()}
          label="Add a sub-issue"
          not={[here().number, ...taken().filter((link) => sameRepository(link, here())).map((link) => link.number)]}
          more={more}
          onPick={(issue) => props.subs.put(issue.number, true)}
          onClose={() => props.subs.setAt()}
        />
      )}
    </Show>
  );
}

/** The issues under this one, how many are done, and a cross that takes one out. */
export function SubIssues(props: { issue: GithubIssue; tools: ItemTools; subs: SubIssueTools; onOpen(link: GithubLink): void }) {
  const all = () => props.issue.sub_issues;
  const done = () => all().filter((link) => (link.state ?? "open") !== "open").length;
  const mayChange = () => props.issue.details.can_manage && !props.tools.frozen();
  return (
    <Show when={all().length > 0 || props.subs.problem() !== undefined}>
      <section class="gh-card gh-subs" aria-label="Sub-issues">
        <div class="gh-card-head">
          <b>Sub-issues</b> {done()} of {all().length} done
          <span class="gh-subs-bar" aria-hidden="true">
            <span style={{ width: `${all().length === 0 ? 0 : (100 * done()) / all().length}%` }} />
          </span>
          <Show when={mayChange()}>
            <button
              type="button"
              class="gh-icon-button"
              aria-label="Add a sub-issue"
              title="Add a sub-issue"
              aria-haspopup="menu"
              aria-expanded={props.subs.at() !== undefined}
              onClick={(event) => props.subs.setAt(pointAt(event.currentTarget))}
            >
              <GhIcon name="plus" />
            </button>
          </Show>
        </div>
        <Show when={props.subs.problem()}>
          {(problem) => (
            <p class="gh-error gh-subs-problem" role="alert">
              {problem()}
            </p>
          )}
        </Show>
        <ul>
          <Each of={all()} key={(link) => link.url}>
            {(link) => {
              const mark = () => stateMark({ kind: "issue", state: link().state ?? "open", draft: false });
              return (
                <li>
                  <button type="button" class="gh-sub" onClick={() => openNamed(link(), props.issue.summary, props.onOpen)}>
                    <span class={`gh-mark-icon gh-tone-${mark().tone}`}>
                      <GhIcon name={mark().icon} />
                    </span>
                    <span>
                      {link().title} <span class="gh-number">{refIn(link(), props.issue.summary)}</span>
                    </span>
                  </button>
                  <Show when={mayChange() && sameRepository(link(), props.issue.summary)}>
                    <button
                      type="button"
                      class="gh-icon-button gh-sub-out"
                      aria-label={`Take out #${link().number}`}
                      title="Take out"
                      onClick={() => props.subs.put(link().number, false)}
                    >
                      <GhIcon name="cross" />
                    </button>
                  </Show>
                </li>
              );
            }}
          </Each>
        </ul>
      </section>
    </Show>
  );
}
