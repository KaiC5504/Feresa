import { onMount, Show } from "solid-js";
import { openLink } from "../chat/links";
import type { GithubLink } from "../protocol/GithubLink";
import type { GithubSummary } from "../protocol/GithubSummary";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import { useNow } from "../state/clock";
import { Alert } from "../ui/Alert";
import { ago, commentsWord } from "./format";
import { linkedSession } from "./GithubList";
import { CommentBox } from "./CommentBox";
import { DeleteComment } from "./DeleteComment";
import { Flags, ItemHead } from "./ItemHead";
import { createItemTools } from "./itemTools";
import { isLocal, linkOf, refIn } from "./links";
import { Crumb, GhButton, Problem, SkeletonRows } from "./parts";
import { SideColumn } from "./SideColumn";
import type { GithubStore } from "./store";
import { createSubIssues, openNamed, SubIssuePicker, SubIssues } from "./SubIssues";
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
              <GhButton kind="primary" icon="play" onClick={() => props.onStart(linkOf(summary()))}>Start session</GhButton>
            }
          >
            {(id) => (
              <GhButton icon="term" onClick={() => props.onGoToSession(id())}>Go to session</GhButton>
            )}
          </Show>
          <Show when={!isLocal(summary())}>
            <GhButton kind="ghost" icon="ext" onClick={() => openLink(summary().url)}>GitHub</GhButton>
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
  /** Another issue or pull request of the project. */
  onOpenItem(link: GithubLink): void;
  /** Opens the form for a new issue under this one. */
  onNewSubIssue(parent: GithubLink): void;
  /** Given for an issue on this PC whose project is on GitHub by now. */
  post?: { run(): void; posting: boolean; problem?: string };
}) {
  const now = useNow();
  const projectId = () => props.project.id;
  const tools = createItemTools({
    store: props.store,
    projectId: projectId(),
    kind: "issue",
    number: props.number,
    get frozen() {
      return props.post?.posting === true;
    },
  });
  const subs = createSubIssues(tools);
  // Posting ends on the issue on GitHub, without what was typed here.
  const unsent = () => {
    if (tools.reply().reply.trim() !== "") return "Send or clear your comment first";
    return Object.keys(tools.edits()).length > 0 ? "Save or cancel your edit first" : undefined;
  };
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
          closedAs={issue()?.closed_as}
          tools={tools}
          canEdit={issue()?.around.can_edit === true}
          line={
            <>
              <Show when={issue()?.duplicate_of}>
                {(of) => (
                  <span>
                    of{" "}
                    <button type="button" class="gh-link" title={of().title} onClick={() => openNamed(of(), summary()!, props.onOpenItem)}>
                      {refIn(of(), summary()!)}
                    </button>
                  </span>
                )}
              </Show>
              <Show when={summary()}>
                {(s) => (
                  <span>
                    {s().author} opened {ago(s().created_ms, now())} · {commentsWord(s().comments)}
                  </span>
                )}
              </Show>
              <Show when={issue()?.parent}>
                {(parent) => (
                  <span>
                    Part of{" "}
                    <button type="button" class="gh-link" onClick={() => openNamed(parent(), summary()!, props.onOpenItem)}>
                      {refIn(parent(), summary()!)} {parent().title}
                    </button>
                  </span>
                )}
              </Show>
              <Show when={issue()}>{(it) => <Flags pinned={it().pinned} locked={it().details.locked} />}</Show>
            </>
          }
          actions={
            <>
              <ItemActions summary={summary()} sessionId={sessionId()} onStart={props.onStart} onGoToSession={props.onGoToSession} />
              <Show when={summary()?.state === "open" && props.post}>
                {(post) => (
                  <GhButton disabled={post().posting || unsent() !== undefined} title={unsent()} onClick={() => post().run()}>
                    {post().posting ? "Posting…" : "Post to GitHub"}
                  </GhButton>
                )}
              </Show>
            </>
          }
        />
        <Alert class="gh-error" text={props.post?.problem} />
        <Show when={load()?.state === "failed" && load()?.message}>
          {(message) => <Problem message={message()} onRetry={() => props.store.loadIssue(projectId(), props.number)} />}
        </Show>
        <Show when={issue()} fallback={<Show when={load()?.state !== "failed"}><SkeletonRows count={3} /></Show>}>
          {(it) => (
            <div class="gh-cols">
              <Timeline
                projectId={projectId()}
                item={it()}
                tools={tools}
                afterBody={<SubIssues issue={it()} tools={tools} subs={subs} onOpen={props.onOpenItem} />}
              >
                <CommentBox
                  store={props.store}
                  projectId={projectId()}
                  summary={it().summary}
                  tools={tools}
                  viewer={(isLocal(it().summary) ? props.store.meta(projectId())?.value?.viewer : props.store.status()?.value?.login) ?? ""}
                  viewerAvatar={props.store.meta(projectId())?.value?.viewer_avatar_url}
                />
              </Timeline>
              <SideColumn store={props.store} projectId={projectId()} item={it()} tools={tools} subs={subs} onOpenPull={props.onOpenItem} />
              <SubIssuePicker
                store={props.store}
                projectId={projectId()}
                issue={it()}
                subs={subs}
                onNew={() => props.onNewSubIssue(linkOf(it().summary))}
              />
            </div>
          )}
        </Show>
      </div>
      <DeleteComment tools={tools} kept={props.store.summary(projectId(), "issue", props.number)?.url === ""} />
    </div>
  );
}
