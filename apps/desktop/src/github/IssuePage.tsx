import { onMount, Show } from "solid-js";
import type { GithubLink } from "../protocol/GithubLink";
import { useNow } from "../state/clock";
import { ago, commentsWord } from "./format";
import { CommentBox } from "./CommentBox";
import { Flags } from "./ItemHead";
import { ItemPage, type ItemPageProps } from "./ItemPage";
import { createItemTools } from "./itemTools";
import { linkOf, refIn } from "./links";
import { GhButton } from "./parts";
import { SideColumn } from "./SideColumn";
import { createSubIssues, openNamed, SubIssuePicker, SubIssues } from "./SubIssues";
import { Timeline } from "./Timeline";

export function IssuePage(props: ItemPageProps & {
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
  onMount(() => {
    props.store.openIssue(projectId(), props.number);
    props.store.ensureMeta(projectId());
  });

  return (
    <ItemPage
      page={props}
      kind="issue"
      load={load()}
      tools={tools}
      closedAs={issue()?.closed_as}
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
      action={
        <Show when={summary()?.state === "open" && props.post}>
          {(post) => (
            <GhButton disabled={post().posting || unsent() !== undefined} title={unsent()} onClick={() => post().run()}>
              {post().posting ? "Posting…" : "Post to GitHub"}
            </GhButton>
          )}
        </Show>
      }
      problem={props.post?.problem}
    >
      {(it) => (
        <div class="gh-cols">
          <Timeline
            projectId={projectId()}
            item={it()}
            tools={tools}
            afterBody={<SubIssues issue={it()} tools={tools} subs={subs} onOpen={props.onOpenItem} />}
          >
            <CommentBox store={props.store} projectId={projectId()} summary={it().summary} tools={tools} />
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
    </ItemPage>
  );
}
