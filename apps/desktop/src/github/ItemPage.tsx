import { type JSX, onCleanup, Show } from "solid-js";
import { openLink } from "../chat/links";
import type { GithubClosedAs } from "../protocol/GithubClosedAs";
import type { GithubKind } from "../protocol/GithubKind";
import type { GithubLink } from "../protocol/GithubLink";
import type { GithubSummary } from "../protocol/GithubSummary";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import { createAsk } from "../state/ask";
import { Alert } from "../ui/Alert";
import type { GithubItem } from "./applied";
import { DeleteComment } from "./DeleteComment";
import { linkedSession } from "./GithubList";
import { ItemHead } from "./ItemHead";
import { BODY, type ItemTools } from "./itemTools";
import { isLocal, linkOf } from "./links";
import { ByOutsider } from "./OutsideText";
import { Crumb, GhButton, Problem, SkeletonRows } from "./parts";
import { PullFiles } from "./PullFiles";
import type { GithubStore, Load } from "./store";

export type ItemPageProps = {
  store: GithubStore;
  project: Project;
  number: number;
  sessions: Session[];
  /** The session Back goes to; else the list. */
  backTo?: string;
  onBack(): void;
  onStart(from: GithubLink): void;
  onGoToSession(sessionId: string): void;
};

/** What an issue's and a pull request's page share: all around the item itself. */
export function ItemPage<T extends GithubItem>(props: {
  page: ItemPageProps;
  kind: GithubKind;
  load?: Load<T>;
  tools: ItemTools;
  closedAs?: GithubClosedAs;
  line: JSX.Element;
  /** Beside Start session, or Go to session when one is linked. */
  action?: JSX.Element;
  problem?: string;
  /** Whether a pull request's files show, which take the whole width. */
  onFiles?: boolean;
  /** Shows the description, where another tab of the page can be in front of it. */
  showBody?(): void;
  children(item: () => T): JSX.Element;
}) {
  const { page } = props;
  const projectId = () => page.project.id;
  const listed = () => page.store.summary(projectId(), props.kind, page.number);
  const summary = () => props.load?.value?.summary ?? listed();
  const retry = () => page.store[props.kind === "issue" ? "loadIssue" : "loadPull"](projectId(), page.number);
  /** The description's marks; until it is there, the list's word that it waits. */
  const waits = () => {
    const item = props.load?.value;
    if (item === undefined) return listed()?.outside?.description === true;
    return item.around.outside?.state === "waiting";
  };
  const isShady = () => waits() && (props.load?.value?.around.outside?.signs.length ?? 0) > 0;
  const allowing = createAsk();
  let left = false;
  onCleanup(() => (left = true));
  const allowAndStart = () =>
    void allowing.run(async () => {
      const { around, summary } = props.load!.value!;
      await props.tools.allow(BODY, around.outside!, "text");
      if (!left) page.onStart(linkOf(summary));
    });
  const Start = (own: { summary: GithubSummary }) => (
    <Show
      when={waits()}
      fallback={<GhButton kind="primary" icon="play" disabled={allowing.busy()} onClick={() => page.onStart(linkOf(own.summary))}>Start session</GhButton>}
    >
      <ByOutsider />
      <Show
        when={isShady()}
        fallback={
          <GhButton kind="primary" icon="play" disabled={props.load?.value === undefined || allowing.busy()} onClick={allowAndStart}>
            Allow and start
          </GhButton>
        }
      >
        <GhButton
          kind="primary"
          onClick={() => {
            props.showBody?.();
            props.tools.goToBody();
          }}
        >
          Check it first
        </GhButton>
      </Show>
    </Show>
  );
  return (
    <div class="gh-scroll ui-grow" classList={{ "gh-on-files": props.onFiles }} aria-busy={props.load?.state === "loading"}>
      <div class="gh-in">
        <Crumb kind={props.kind} project={page.project.name} backTo={page.backTo} onBack={page.onBack} />
        <ItemHead
          kind={props.kind}
          number={page.number}
          summary={summary()}
          closedAs={props.closedAs}
          tools={props.tools}
          canEdit={props.load?.value?.around.can_edit === true}
          line={props.line}
          actions={
            <>
              <Show when={summary()}>
                {(summary) => (
                  <>
                    <Show
                      when={linkedSession(summary(), page.sessions, projectId())}
                      fallback={<Start summary={summary()} />}
                    >
                      {(id) => <GhButton icon="term" onClick={() => page.onGoToSession(id())}>Go to session</GhButton>}
                    </Show>
                    <Show when={!isLocal(summary())}>
                      <GhButton kind="ghost" icon="ext" onClick={() => openLink(summary().url)}>GitHub</GhButton>
                    </Show>
                  </>
                )}
              </Show>
              {props.action}
            </>
          }
        />
        <Alert class="gh-error" text={allowing.problem() ?? props.problem} />
        <Show when={props.load?.state === "failed" && props.load.message}>
          {(message) => <Problem message={message()} onRetry={retry} />}
        </Show>
        <Show when={props.load?.value} fallback={<Show when={props.load?.state !== "failed"}><SkeletonRows count={3} /></Show>}>
          {props.children}
        </Show>
      </div>
      <Show when={props.onFiles}>
        <PullFiles store={page.store} projectId={projectId()} number={page.number} />
      </Show>
      <DeleteComment tools={props.tools} kept={listed()?.url === ""} />
    </div>
  );
}
