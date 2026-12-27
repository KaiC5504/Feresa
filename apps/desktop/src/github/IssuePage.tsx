import { createSignal, For, onMount, Show } from "solid-js";
import { openLink } from "../chat/links";
import type { GithubKind } from "../protocol/GithubKind";
import type { GithubLink } from "../protocol/GithubLink";
import type { GithubSummary } from "../protocol/GithubSummary";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import { useNow } from "../state/clock";
import { ago, commentsWord } from "./format";
import { linkedSession } from "./GithubList";
import { GhIcon } from "./icons";
import { isLocal, linkOf } from "./links";
import { CommentBox, Crumb, ItemHead, Labels, Problem, SkeletonRows } from "./parts";
import type { GithubStore } from "./store";
import { Timeline } from "./Timeline";

/** Start session, or Go to session when one is linked, and GitHub; the same on both item pages. */
export function ItemActions(props: {
  summary?: GithubSummary;
  sessionId?: string;
  onStart(from: GithubLink): void;
  onGoToSession(sessionId: string): void;
}) {
  return (
    <Show when={props.summary}>
      {(summary) => (
        <>
          <Show
            when={props.sessionId}
            fallback={
              <button type="button" class="gh-pill gh-primary" onClick={() => props.onStart(linkOf(summary()))}>
                <GhIcon name="play" />
                Start session
              </button>
            }
          >
            {(id) => (
              <button type="button" class="gh-pill" onClick={() => props.onGoToSession(id())}>
                <GhIcon name="term" />
                Go to session
              </button>
            )}
          </Show>
          <Show when={!isLocal(summary())}>
            <button type="button" class="gh-pill gh-ghost" onClick={() => openLink(summary().url)}>
              <GhIcon name="ext" />
              GitHub
            </button>
          </Show>
        </>
      )}
    </Show>
  );
}

export function IssuePage(props: {
  store: GithubStore;
  project: Project;
  number: number;
  sessions: Session[];
  onBack(): void;
  onStart(from: GithubLink): void;
  onGoToSession(sessionId: string): void;
  onOpenItem(kind: GithubKind, number: number): void;
  /** Given for an issue on this PC whose project is on GitHub by now. */
  post?: { run(): void; posting: boolean; problem?: string };
}) {
  const now = useNow();
  // Posting ends on the issue on GitHub, without what was typed here.
  const [unsent, setUnsent] = createSignal(false);
  const projectId = () => props.project.id;
  const load = () => props.store.issue(projectId(), props.number);
  const issue = () => load()?.value;
  const summary = () => issue()?.summary ?? props.store.summary(projectId(), "issue", props.number);
  const sessionId = () => {
    const s = summary();
    return s === undefined ? undefined : linkedSession(s, props.sessions, projectId());
  };
  onMount(() => {
    props.store.openIssue(projectId(), props.number);
    props.store.ensureMeta(projectId());
  });

  return (
    <div class="gh-scroll" aria-busy={load()?.state === "loading"}>
      <div class="gh-in">
        <Crumb kind="issue" project={props.project.name} onBack={props.onBack} />
        <ItemHead
          kind="issue"
          number={props.number}
          summary={summary()}
          line={
            <Show when={summary()}>
              {(s) => (
                <span>
                  {s().author} opened {ago(s().created_ms, now())} · {commentsWord(s().comments)}
                </span>
              )}
            </Show>
          }
          actions={
            <>
              <ItemActions summary={summary()} sessionId={sessionId()} onStart={props.onStart} onGoToSession={props.onGoToSession} />
              <Show when={summary()?.state === "open" && props.post}>
                {(post) => (
                  <button
                    type="button"
                    class="gh-pill"
                    disabled={post().posting || unsent()}
                    title={unsent() ? "Send or clear your comment first" : undefined}
                    onClick={() => post().run()}
                  >
                    {post().posting ? "Posting…" : "Post to GitHub"}
                  </button>
                )}
              </Show>
            </>
          }
        />
        <Show when={props.post?.problem}>
          {(problem) => (
            <p class="gh-error" role="alert">
              {problem()}
            </p>
          )}
        </Show>
        <Show when={issue()}>
          {(it) => (
            <div class="gh-facts">
              <Show when={it().summary.labels.length > 0}>
                <span>
                  <b>Labels</b>
                  <Labels labels={it().summary.labels} />
                </span>
              </Show>
              <Show when={it().assignees.length > 0}>
                <span>
                  <b>{it().assignees.length === 1 ? "Assignee" : "Assignees"}</b>
                  {it().assignees.join(", ")}
                </span>
              </Show>
              <For each={it().linked}>
                {(link) => (
                  <span>
                    <b>Pull request</b>
                    <button type="button" class="gh-link" onClick={() => props.onOpenItem(link.kind, link.number)}>
                      #{link.number} {link.title}
                    </button>
                  </span>
                )}
              </For>
            </div>
          )}
        </Show>
        <Show when={load()?.state === "failed" && load()?.message}>
          {(message) => <Problem message={message()} onRetry={() => props.store.loadIssue(projectId(), props.number)} />}
        </Show>
        <Show when={issue()} fallback={<Show when={load()?.state !== "failed"}><SkeletonRows count={3} /></Show>}>
          {(it) => (
            <Timeline
              projectId={projectId()}
              author={it().summary.author}
              authorAvatar={it().summary.avatar_url}
              createdMs={it().summary.created_ms}
              bodyHtml={it().body_html}
              markdown={it().markdown}
              entries={it().timeline}
              moreUrl={it().more_on_github ? it().summary.url : undefined}
            >
              <CommentBox
                kind="issue"
                state={it().summary.state}
                viewer={(isLocal(it().summary) ? props.store.meta(projectId())?.value?.viewer : props.store.status()?.value?.login) ?? ""}
                viewerAvatar={props.store.meta(projectId())?.value?.viewer_avatar_url}
                locked={props.post?.posting}
                onUnsent={setUnsent}
                onComment={(body) => props.store.comment(projectId(), "issue", props.number, body)}
                onSetOpen={(open) => props.store.setOpen(projectId(), "issue", props.number, open)}
              />
            </Timeline>
          )}
        </Show>
      </div>
    </div>
  );
}
