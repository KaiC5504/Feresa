import { createEffect, createMemo, createSignal, type JSX, Match, on, Show, Switch } from "solid-js";
import { useConnection } from "../client/connection";
import { EmptyState } from "../flows/EmptyState";
import { Menu, type Point } from "../flows/Menu";
import type { GithubKind } from "../protocol/GithubKind";
import type { GithubLink } from "../protocol/GithubLink";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import type { GithubView, StartFailure } from "../state/app";
import { Icon } from "../ui/Icon";
import { kindWords } from "./format";
import { GithubList } from "./GithubList";
import { GhIcon, GithubMark } from "./icons";
import { IssuePage } from "./IssuePage";
import { NewIssue } from "./NewIssue";
import { NewPull, PickSession } from "./NewPull";
import { PullPage } from "./PullPage";
import { Problem } from "./parts";
import { createGithubStore, type GithubStore } from "./store";
import { WorkStrip } from "./WorkStrip";
import "./github.css";

const INSTALL = "winget install GitHub.cli";
const SIGN_IN = "gh auth login";

/**
 * One project's issues or pull requests, and the item or form opened in place of the list. The view
 * is the app's; the page changes it only through `onView`.
 */
export function GithubPage(props: {
  projects: Project[];
  sessions: Session[];
  view: GithubView;
  onView(view: Partial<GithubView>): void;
  onStart(projectId: string, from: GithubLink): void;
  /** Starts ticked issues straight from the list; resolves to the ones that did not start. */
  onStartIssues?(projectId: string, issues: GithubLink[], together: boolean): Promise<StartFailure[]>;
  /** A session a start made but not its first chat; its issues can be ticked again. */
  leftover?(sessionId: string): boolean;
  onGoToSession(sessionId: string): void;
  /** The project's draft issues, shown above its open issues. */
  drafts?: (projectId: string) => JSX.Element;
  /** The window's store, so what the page read shows at once when it opens again; else one of its own. */
  store?: GithubStore;
}) {
  const store = props.store ?? createGithubStore(useConnection());
  store.loadStatus();
  const onGithub = () => props.projects.filter((p) => p.github !== undefined);
  const project = () => props.projects.find((p) => p.id === props.view.projectId);
  const ready = () => store.status()?.value?.state === "ready";
  const [menuAt, setMenuAt] = createSignal<Point>();
  createEffect(() => store.keepTicksFor(props.view.projectId));

  // Lists and counts are asked beside `gh auth status`, not after it: it takes about half a second
  // and is nearly always ready. Only a status known not to be ready holds them back.
  const mayAsk = createMemo(() => {
    const status = store.status();
    return status?.value === undefined ? status?.state !== "failed" : status.value.state === "ready";
  });
  createEffect(
    on([() => (project()?.github === undefined ? undefined : project()!.id), mayAsk], ([id, ok]) => {
      if (id !== undefined && ok) store.loadCounts(id);
    }),
  );

  const show = (view: Partial<GithubView>) => props.onView({ projectId: props.view.projectId, ...view });
  const listOf = (kind: GithubKind) => show({ kind });

  function Head() {
    const count = (kind: GithubKind) => {
      const counts = project() === undefined ? undefined : store.counts(project()!.id);
      return counts === undefined ? undefined : kind === "issue" ? counts.issues : counts.pulls;
    };
    const kindButton = (kind: GithubKind) => (
      <button type="button" aria-pressed={props.view.kind === kind} onClick={() => listOf(kind)}>
        <GhIcon name={kind === "issue" ? "issue" : "pr"} />
        {kindWords[kind].many} <Show when={count(kind)}>{(n) => <span class="gh-count">{n()}</span>}</Show>
      </button>
    );
    return (
      <header class="gh-head">
        <h1 class="gh-title">
          <GithubMark />
          GitHub
        </h1>
        <Show when={onGithub().length > 0}>
          <button
            type="button"
            class="gh-pill"
            aria-haspopup="menu"
            aria-expanded={menuAt() !== undefined}
            onClick={(event) => {
              const box = event.currentTarget.getBoundingClientRect();
              setMenuAt({ x: box.left, y: box.bottom + 6 });
            }}
          >
            <Icon name="folder" />
            {project()?.name ?? "Pick a project"}
          </button>
          <Show when={project()?.github}>
            <div class="gh-kinds" role="group" aria-label="Kind">
              {kindButton("issue")}
              {kindButton("pull")}
            </div>
            <span class="gh-space" />
            <Show when={ready()}>
              <button
                type="button"
                class="gh-pill gh-primary"
                onClick={() => show(props.view.kind === "issue" ? { form: "new_issue" } : { form: "new_pull" })}
              >
                <Icon name="plus" />
                New {kindWords[props.view.kind].one}
              </button>
            </Show>
          </Show>
        </Show>
        <Show when={menuAt()}>
          {(at) => (
            <Menu
              at={at()}
              label="Projects on GitHub"
              entries={onGithub().map((p) => ({
                label: p.name,
                detail: `${p.github!.owner}/${p.github!.repo}`,
                checked: p.id === props.view.projectId,
                onSelect: () => props.onView({ projectId: p.id, kind: props.view.kind }),
              }))}
              onClose={() => setMenuAt()}
            />
          )}
        </Show>
      </header>
    );
  }

  /** What stops the page before any list: no project on GitHub, or `gh` known not to be ready. */
  const blocked = () => {
    if (onGithub().length === 0) return "none";
    if (project()?.github === undefined) return "not_on_github";
    const status = store.status();
    if (status?.value === undefined) return status?.state === "failed" ? "failed" : undefined;
    if (status.value.state !== "ready") return status.value.state;
    return undefined;
  };

  return (
    <section class="gh-page" aria-label="GitHub">
      <Switch>
        <Match when={blocked()}>
          {(why) => (
            <>
              <Head />
              <Switch>
                <Match when={why() === "none"}>
                  <EmptyState
                    title="No project on GitHub"
                    text="Projects whose git remote is on GitHub show their issues and pull requests here."
                  />
                </Match>
                <Match when={why() === "not_on_github"}>
                  <EmptyState title={`${project()?.name ?? "This project"} is not on GitHub`} text="Its git remote is not on GitHub." />
                </Match>
                <Match when={why() === "missing"}>
                  <EmptyState title="GitHub CLI is not installed" text="Feresa reads GitHub through gh. Install it from a terminal:">
                    <code class="gh-command">{INSTALL}</code>
                    <button type="button" class="gh-pill" onClick={store.loadStatus}>
                      Try again
                    </button>
                  </EmptyState>
                </Match>
                <Match when={why() === "signed_out"}>
                  <EmptyState title="Sign in to GitHub" text="Feresa reads GitHub through gh, which is signed out. Sign in from a terminal:">
                    <code class="gh-command">{SIGN_IN}</code>
                    <button type="button" class="gh-pill" onClick={store.loadStatus}>
                      Try again
                    </button>
                  </EmptyState>
                </Match>
                <Match when={why() === "failed"}>
                  <Problem message={store.status()?.message ?? "Could not reach GitHub."} onRetry={store.loadStatus} />
                </Match>
              </Switch>
            </>
          )}
        </Match>
        <Match when={props.view.open?.kind === "issue" && props.view.open} keyed>
          {(open) => (
            <IssuePage
              store={store}
              project={project()!}
              number={open.number}
              sessions={props.sessions}
              onBack={() => listOf(props.view.kind)}
              onStart={(from) => props.onStart(props.view.projectId, from)}
              onGoToSession={props.onGoToSession}
              onOpenItem={(kind, number) => show({ open: { kind, number } })}
            />
          )}
        </Match>
        <Match when={props.view.open?.kind === "pull" && props.view.open} keyed>
          {(open) => (
            <PullPage
              store={store}
              project={project()!}
              number={open.number}
              sessions={props.sessions}
              onBack={() => listOf(props.view.kind)}
              onStart={(from) => props.onStart(props.view.projectId, from)}
              onGoToSession={props.onGoToSession}
            />
          )}
        </Match>
        <Match when={props.view.form === "new_issue"}>
          <NewIssue
            store={store}
            project={project()!}
            onBack={() => listOf("issue")}
            onCreated={(link) => show({ kind: "issue", open: { kind: "issue", number: link.number } })}
          />
        </Match>
        <Match when={props.view.form === "new_pull"}>
          <PickSession
            store={store}
            project={project()!}
            sessions={props.sessions}
            onBack={() => listOf("pull")}
            onPick={(sessionId) => show({ kind: "pull", form: { newPull: sessionId } })}
          />
        </Match>
        <Match when={typeof props.view.form === "object" && props.view.form} keyed>
          {(form) => (
            <NewPull
              store={store}
              project={project()!}
              sessionId={form.newPull}
              session={props.sessions.find((s) => s.id === form.newPull)}
              onBack={() => listOf("pull")}
              onOpen={(link) => show({ kind: "pull", open: { kind: "pull", number: link.number } })}
            />
          )}
        </Match>
        <Match when={true}>
          <Head />
          <Show when={props.view.kind === "issue" && props.view.projectId} keyed>
            {(projectId) => (
              <WorkStrip
                projectId={projectId}
                sessions={props.sessions}
                onOpenIssue={(number) => show({ kind: "issue", open: { kind: "issue", number } })}
                onGoToSession={props.onGoToSession}
              />
            )}
          </Show>
          <Show when={`${props.view.projectId}\n${props.view.kind}`} keyed>
            <GithubList
              store={store}
              projectId={props.view.projectId}
              kind={props.view.kind}
              sessions={props.sessions}
              above={props.drafts?.(props.view.projectId)}
              onOpen={(summary) => show({ kind: props.view.kind, open: { kind: summary.kind, number: summary.number } })}
              onStartIssues={
                props.view.kind === "issue" && props.onStartIssues !== undefined
                  ? (issues, together) => props.onStartIssues!(props.view.projectId, issues, together)
                  : undefined
              }
              leftover={props.leftover}
              onRefresh={() => store.loadCounts(props.view.projectId)}
              openCount={(() => {
                const counts = store.counts(props.view.projectId);
                return counts === undefined ? undefined : props.view.kind === "issue" ? counts.issues : counts.pulls;
              })()}
            />
          </Show>
        </Match>
      </Switch>
    </section>
  );
}
