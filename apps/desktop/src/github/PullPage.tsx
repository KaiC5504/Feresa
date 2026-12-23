import { createEffect, createMemo, createSignal, For, Match, onCleanup, onMount, Show, Switch } from "solid-js";
import type { GithubCommit } from "../protocol/GithubCommit";
import type { GithubLink } from "../protocol/GithubLink";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import { useNow } from "../state/clock";
import { Checks, checksLine } from "./Checks";
import { ago, dayLabel } from "./format";
import { linkedSession } from "./GithubList";
import { GhIcon } from "./icons";
import { ItemActions } from "./IssuePage";
import { CommentBox, Crumb, ItemHead, Problem, SkeletonRows } from "./parts";
import { PullFiles } from "./PullFiles";
import type { GithubStore } from "./store";
import { Timeline } from "./Timeline";

/** How often a running check is asked about. */
const CHECKS_MS = 5000;
/** How long the asks go on once none runs: GitHub lists new checks some seconds after a push, or after the jobs they wait for. */
const SETTLE_MS = 30_000;

type Tab = "conversation" | "commits" | "checks" | "files";

/** Commits under the day they were made, oldest first as GitHub lists them. */
function byDay(commits: GithubCommit[], now: number): { day: string; commits: GithubCommit[] }[] {
  const days: { day: string; commits: GithubCommit[] }[] = [];
  for (const commit of commits) {
    const day = dayLabel(commit.committed_ms, now);
    const last = days.at(-1);
    if (last?.day === day) last.commits.push(commit);
    else days.push({ day, commits: [commit] });
  }
  return days;
}

export function PullPage(props: {
  store: GithubStore;
  project: Project;
  number: number;
  sessions: Session[];
  onBack(): void;
  onStart(from: GithubLink): void;
  onGoToSession(sessionId: string): void;
}) {
  const now = useNow();
  const projectId = () => props.project.id;
  const load = () => props.store.pull(projectId(), props.number);
  const pull = () => load()?.value;
  const summary = () => pull()?.summary ?? props.store.summary(projectId(), "pull", props.number);
  const sessionId = () => {
    const s = summary();
    return s === undefined ? undefined : linkedSession(s, props.sessions, projectId());
  };
  const [tab, setTab] = createSignal<Tab>("conversation");
  onMount(() => {
    props.store.openPull(projectId(), props.number);
    props.store.openFiles(projectId(), props.number);
    props.store.ensureMeta(projectId());
  });

  const running = createMemo(() => pull()?.checks.some((c) => c.state === "pending") ?? false);
  createEffect((ran: boolean) => {
    const runs = running();
    if (!runs && !ran) return false;
    const timer = setInterval(() => void props.store.refreshChecks(projectId(), props.number), CHECKS_MS);
    onCleanup(() => clearInterval(timer));
    if (!runs) {
      const settled = setTimeout(() => clearInterval(timer), SETTLE_MS);
      onCleanup(() => clearTimeout(settled));
    }
    return runs;
  }, false);

  const tabButton = (id: Tab, label: string, count?: number) => (
    <button type="button" role="tab" aria-selected={tab() === id} onClick={() => setTab(id)}>
      {label}
      <Show when={count !== undefined}>
        {" "}
        <span class="gh-count">{count}</span>
      </Show>
    </button>
  );

  return (
    <div class="gh-scroll" classList={{ "gh-on-files": tab() === "files" }} aria-busy={load()?.state === "loading"}>
      <div class="gh-in">
        <Crumb kind="pull" project={props.project.name} onBack={props.onBack} />
        <ItemHead
          kind="pull"
          number={props.number}
          summary={summary()}
          line={
            <Show when={pull()}>
              {(p) => (
                <span>
                  {p().summary.author} wants to merge {p().commits.length} {p().commits.length === 1 ? "commit" : "commits"} into{" "}
                  <span class="gh-mono gh-branch">{p().base}</span> from{" "}
                  <span class="gh-mono gh-branch">{p().head_owner === undefined ? p().head : `${p().head_owner}:${p().head}`}</span>
                </span>
              )}
            </Show>
          }
          actions={
            <ItemActions summary={summary()} sessionId={sessionId()} onStart={props.onStart} onGoToSession={props.onGoToSession} />
          }
        />
        <Show when={load()?.state === "failed" && load()?.message}>
          {(message) => <Problem message={message()} onRetry={() => props.store.loadPull(projectId(), props.number)} />}
        </Show>
        <Show when={pull()} fallback={<Show when={load()?.state !== "failed"}><SkeletonRows count={3} /></Show>}>
          {(p) => (
            <>
              <div class="gh-subtabs" role="tablist" aria-label="Pull request">
                {tabButton("conversation", "Conversation")}
                {tabButton("commits", "Commits", p().commits.length)}
                {tabButton("checks", "Checks", p().checks.length)}
                {tabButton("files", "Files changed", p().changed_files)}
              </div>
              <Switch>
                <Match when={tab() === "conversation"}>
                  <Timeline
                    projectId={projectId()}
                    author={p().summary.author}
                    authorAvatar={p().summary.avatar_url}
                    createdMs={p().summary.created_ms}
                    bodyHtml={p().body_html}
                    entries={p().timeline}
                    moreUrl={p().more_on_github ? p().summary.url : undefined}
                    afterBody={
                      <Show when={p().checks.length > 0}>
                        <article class="gh-entry" aria-label="Checks">
                          <span class="gh-avatar" aria-hidden="true">
                            <GhIcon name="check" />
                          </span>
                          <div class="gh-card">
                            <div class="gh-card-head">
                              <b>Checks</b> {checksLine(p().checks)}
                            </div>
                            <Checks checks={p().checks} />
                          </div>
                        </article>
                      </Show>
                    }
                  >
                    <CommentBox
                      kind="pull"
                      state={p().summary.state}
                      viewer={props.store.status()?.value?.login ?? ""}
                      viewerAvatar={props.store.meta(projectId())?.value?.viewer_avatar_url}
                      onComment={(body) => props.store.comment(projectId(), "pull", props.number, body)}
                      onSetOpen={(open) => props.store.setOpen(projectId(), "pull", props.number, open)}
                    />
                  </Timeline>
                </Match>
                <Match when={tab() === "commits"}>
                  <Show when={p().commits.length > 0} fallback={<p class="gh-note">No commits.</p>}>
                    <For each={byDay(p().commits, now())}>
                      {(group) => (
                        <>
                          <div class="gh-day">
                            <GhIcon name="commit" />
                            {group.day}
                          </div>
                          <div class="gh-card">
                            <For each={group.commits}>
                              {(commit) => (
                                <div class="gh-commit">
                                  <span class="gh-commit-headline">{commit.headline}</span>
                                  <span class="gh-commit-sha gh-mono">{commit.sha.slice(0, 7)}</span>
                                  <span class="gh-commit-who">
                                    {commit.author} · {ago(commit.committed_ms, now())}
                                  </span>
                                </div>
                              )}
                            </For>
                          </div>
                        </>
                      )}
                    </For>
                  </Show>
                </Match>
                <Match when={tab() === "checks"}>
                  <Show when={p().checks.length > 0} fallback={<p class="gh-note">No checks ran.</p>}>
                    <div class="gh-card">
                      <Checks checks={p().checks} />
                    </div>
                    <p class="gh-hint">A check's log opens on GitHub.</p>
                  </Show>
                </Match>
              </Switch>
            </>
          )}
        </Show>
      </div>
      <Show when={tab() === "files"}>
        <PullFiles store={props.store} projectId={projectId()} number={props.number} />
      </Show>
    </div>
  );
}
