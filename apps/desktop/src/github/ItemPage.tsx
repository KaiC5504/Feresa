import { type JSX, Show } from "solid-js";
import { openLink } from "../chat/links";
import type { GithubClosedAs } from "../protocol/GithubClosedAs";
import type { GithubKind } from "../protocol/GithubKind";
import type { GithubLink } from "../protocol/GithubLink";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import { Alert } from "../ui/Alert";
import type { GithubItem } from "./applied";
import { DeleteComment } from "./DeleteComment";
import { linkedSession } from "./GithubList";
import { ItemHead } from "./ItemHead";
import type { ItemTools } from "./itemTools";
import { isLocal, linkOf } from "./links";
import { Crumb, GhButton, Problem, SkeletonRows } from "./parts";
import { PullFiles } from "./PullFiles";
import type { GithubStore, Load } from "./store";

export type ItemPageProps = {
  store: GithubStore;
  project: Project;
  number: number;
  sessions: Session[];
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
  children(item: () => T): JSX.Element;
}) {
  const { page } = props;
  const projectId = () => page.project.id;
  const listed = () => page.store.summary(projectId(), props.kind, page.number);
  const summary = () => props.load?.value?.summary ?? listed();
  const retry = () => page.store[props.kind === "issue" ? "loadIssue" : "loadPull"](projectId(), page.number);
  return (
    <div class="gh-scroll ui-grow" classList={{ "gh-on-files": props.onFiles }} aria-busy={props.load?.state === "loading"}>
      <div class="gh-in">
        <Crumb kind={props.kind} project={page.project.name} onBack={page.onBack} />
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
                      fallback={<GhButton kind="primary" icon="play" onClick={() => page.onStart(linkOf(summary()))}>Start session</GhButton>}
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
        <Alert class="gh-error" text={props.problem} />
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
