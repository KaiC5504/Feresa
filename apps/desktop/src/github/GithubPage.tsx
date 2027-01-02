import { createEffect, createMemo, createSignal, type JSX, Match, on, Show, Switch } from "solid-js";
import { useConnection } from "../client/connection";
import { EmptyState } from "../flows/EmptyState";
import { Menu, type Point } from "../flows/Menu";
import type { GithubKind } from "../protocol/GithubKind";
import type { GithubLink } from "../protocol/GithubLink";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import type { GithubView, StartFailure } from "../state/app";
import { below } from "../shell/menuPoint";
import { byPosition } from "../state/order";
import { Icon } from "../ui/Icon";
import { ProjectIcon } from "../ui/ProjectIcon";
import { kindWords } from "./format";
import { GithubList } from "./GithubList";
import { GhIcon, GithubMark } from "./icons";
import { IssuePage } from "./IssuePage";
import { isLocal } from "./links";
import { createLocalIssues, isKeptHere, type LocalIssues } from "./localIssues";
import { LocalStrip } from "./LocalStrip";
import { dropEmptySubIssue, NewIssue, writeSubIssue } from "./NewIssue";
import { NewPull, PickSession } from "./NewPull";
import { PullPage } from "./PullPage";
import { GhButton, Problem } from "./parts";
import { createGithubStore, type GithubStore } from "./store";
import { WorkStrip } from "./WorkStrip";
import "./github.css";

/** How `gh` is made ready, by its state. */
const STEPS: Record<string, { title: string; text: string; command: string }> = {
  missing: {
    title: "GitHub CLI is not installed",
    text: "Feresa reads GitHub through gh. Install it from a terminal:",
    command: "winget install GitHub.cli",
  },
  signed_out: {
    title: "Sign in to GitHub",
    text: "Feresa reads GitHub through gh, which is signed out. Sign in from a terminal:",
    command: "gh auth login",
  },
};

/**
 * One project's issues or pull requests, and the item or form opened in place of the list. A project
 * without a GitHub remote has the issues Feresa keeps itself. The view is the app's; the page changes
 * it only through `onView`.
 */
export function GithubPage(props: {
  projects: Project[];
  sessions: Session[];
  view: GithubView;
  /** The session the open item was opened in; Back goes there instead of to the list. */
  openedIn?: Session;
  onView(view: Partial<GithubView>): void;
  onStart(projectId: string, from: GithubLink): void;
  /** Starts ticked issues straight from the list; resolves to the ones that did not start. */
  onStartIssues?(projectId: string, issues: GithubLink[], together: boolean): Promise<StartFailure[]>;
  /** What such a start is at. */
  startStep?(projectId: string): string | undefined;
  /** A session a start made but not its first chat; its issues can be ticked again. */
  leftover?(sessionId: string): boolean;
  onGoToSession(sessionId: string): void;
  /** The project's draft issues, shown above its open issues. */
  drafts?: (projectId: string) => JSX.Element;
  /** The other device a project is only on. */
  onlyOn?(projectId: string): { name: string } | undefined;
  /** The window's store, so what the page read shows at once when it opens again; else one of its own. */
  store?: GithubStore;
  local?: LocalIssues;
}) {
  const conn = useConnection();
  const github = props.store ?? createGithubStore(conn);
  const local = props.local ?? createLocalIssues(conn, github);
  const project = () => props.projects.find((p) => p.id === props.view.projectId);
  const deviceOf = (projectId: string) => props.onlyOn?.(projectId)?.name ?? "this PC";
  const keptHere = createMemo(() => isKeptHere(project()));
  const onGithub = createMemo(() => project()?.github !== undefined);
  const store = () => (keptHere() ? local.store : github);
  const kind = (): GithubKind => (keptHere() ? "issue" : props.view.kind);
  const openIssue = () => (props.view.open?.kind === "issue" ? props.view.open : undefined);
  const openPull = () => (props.view.open?.kind === "pull" && !keptHere() ? props.view.open : undefined);
  /** The store the open issue is in. */
  const issueStore = () => (props.view.open?.local === true ? local.store : store());
  /** What posts the open issue, when it is kept here though the project is on GitHub by now. */
  function postingOf(number: number) {
    if (props.view.open?.local !== true || !onGithub()) return undefined;
    const { projectId } = props.view;
    return { run: () => void postOpen(number), posting: local.posting(projectId) !== undefined, problem: local.problem(projectId) };
  }
  const ready = () => keptHere() || github.status()?.value?.state === "ready";
  const [menuAt, setMenuAt] = createSignal<Point>();
  createEffect(() => {
    github.keepTicksFor(props.view.projectId);
    local.store.keepTicksFor(props.view.projectId);
  });
  createEffect(on(onGithub, (there) => there && github.loadStatus()));

  // Lists and counts are asked beside `gh auth status`, not after it: it takes about half a second
  // and is nearly always ready. Only a status known not to be ready holds them back.
  const mayAsk = createMemo(() => {
    if (keptHere()) return true;
    const status = github.status();
    return status?.value === undefined ? status?.state !== "failed" : status.value.state === "ready";
  });
  createEffect(
    on([() => project()?.id, mayAsk, store], ([id, ok, from]) => {
      if (id !== undefined && ok) from.loadCounts(id);
    }),
  );

  const openIn = (from: GithubStore, kind: GithubKind) => from.counts(props.view.projectId)?.[kind === "issue" ? "issues" : "pulls"];
  const show = (view: Partial<GithubView>) => props.onView({ projectId: props.view.projectId, ...view });
  const listOf = (kind: GithubKind) => show({ kind });
  const back = () => (props.openedIn === undefined ? listOf(props.view.kind) : props.onGoToSession(props.openedIn.id));
  /** From one item to the next, Back still leads to the session the first was opened in. */
  const showItem = (view: Partial<GithubView>) => show({ fromSession: props.view.fromSession, ...view });
  const openItem = (kind: GithubKind, number: number) => showItem({ kind, open: { kind, number } });
  /** Opens an issue Feresa keeps, which stays that one when the project gets its GitHub remote meanwhile. */
  const openLocal = (number: number) => showItem({ kind: props.view.kind, open: { kind: "issue", number, local: true } });
  async function postOpen(number: number) {
    const { projectId } = props.view;
    const link = await local.post(projectId, [number]);
    const now = props.view;
    if (link !== undefined && now.projectId === projectId && now.open?.local === true && now.open.number === number)
      openItem("issue", link.number);
  }

  const Strip = () => (
    <Show when={onGithub() && kind() === "issue" && props.view.projectId} keyed>
      {(projectId) => (
        <LocalStrip local={local} projectId={projectId} on={deviceOf(projectId)} sessions={props.sessions} onOpen={(summary) => openLocal(summary.number)} />
      )}
    </Show>
  );

  function Head() {
    const kindButton = (kind: GithubKind) => (
      <button type="button" class="ui-inline" aria-pressed={props.view.kind === kind} onClick={() => listOf(kind)}>
        <GhIcon name={kind === "issue" ? "issue" : "pr"} />
        {kindWords[kind].many} <Show when={openIn(github, kind)}>{(n) => <span class="gh-count">{n()}</span>}</Show>
      </button>
    );
    return (
      <header class="gh-head ui-row">
        <h1 class="gh-title ui-row">
          <Show
            when={keptHere()}
            fallback={
              <>
                <GithubMark />
                GitHub
              </>
            }
          >
            <GhIcon name="issue" />
            Issues
          </Show>
        </h1>
        <Show when={props.projects.length > 0}>
          <button
            type="button"
            class="gh-pill ui-inline"
            aria-haspopup="menu"
            aria-expanded={menuAt() !== undefined}
            onClick={(event) => setMenuAt(below(event.currentTarget, 0, 6))}
          >
            <ProjectIcon picture={project()?.icon}>
              <Icon name="folder" />
            </ProjectIcon>
            {project()?.name ?? "Pick a project"}
          </button>
          <Show when={project()}>
            <Show
              when={keptHere()}
              fallback={
                <div class="gh-kinds" role="group" aria-label="Kind">
                  {kindButton("issue")}
                  {kindButton("pull")}
                </div>
              }
            >
              <span class="gh-here ui-inline">
                <Icon name="desktop" />
                Only on {deviceOf(props.view.projectId)}
              </span>
            </Show>
            <span class="gh-space" />
            <Show when={ready()}>
              <GhButton
                kind="primary"
                onClick={() => {
                  if (kind() !== "issue") return show({ form: "new_pull" });
                  dropEmptySubIssue(props.view.projectId);
                  show({ form: "new_issue" });
                }}
              >
                <Icon name="plus" />
                New {kindWords[kind()].one}
              </GhButton>
            </Show>
          </Show>
        </Show>
        <Show when={menuAt()}>
          {(at) => (
            <Menu
              at={at()}
              label="Projects"
              entries={[...props.projects].sort(byPosition).map((p) => ({
                label: p.name,
                detail: p.github === undefined ? `Only on ${deviceOf(p.id)}` : `${p.github.owner}/${p.github.repo}`,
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

  /** What stops the page before any list: no project, or `gh` known not to be ready for one on GitHub. */
  const blocked = () => {
    if (project() === undefined) return "none";
    if (keptHere() || props.view.open?.local === true) return undefined;
    const status = github.status();
    if (status?.value === undefined) return status?.state === "failed" ? "failed" : undefined;
    if (status.value.state !== "ready") return status.value.state;
    return undefined;
  };

  return (
    <section class="gh-page ui-stack ui-grow" aria-label={keptHere() ? "Issues" : "GitHub"}>
      <Switch>
        <Match when={blocked()}>
          {(why) => (
            <>
              <Head />
              <Strip />
              <Switch>
                <Match when={why() === "none"}>
                  <EmptyState title="No project yet" text="The issues of your projects show here, on GitHub or kept by Feresa." />
                </Match>
                <Match when={STEPS[why()]}>
                  {(step) => (
                    <EmptyState title={step().title} text={step().text}>
                      <code class="gh-command">{step().command}</code>
                      <GhButton onClick={github.loadStatus}>Try again</GhButton>
                    </EmptyState>
                  )}
                </Match>
                <Match when={why() === "failed"}>
                  <Problem message={github.status()?.message ?? "Could not reach GitHub."} onRetry={github.loadStatus} />
                </Match>
              </Switch>
            </>
          )}
        </Match>
        <Match when={openIssue()} keyed>
          {(open) => (
            <IssuePage
              store={issueStore()}
              project={project()!}
              number={open.number}
              sessions={props.sessions}
              backTo={props.openedIn?.title}
              onBack={back}
              onStart={(from) => props.onStart(props.view.projectId, from)}
              onGoToSession={props.onGoToSession}
              onOpenItem={({ kind, number, url }) => (isLocal({ url }) ? openLocal(number) : showItem({ open: { kind, number } }))}
              onNewSubIssue={(parent) => {
                writeSubIssue(props.view.projectId, parent);
                show({ kind: "issue", form: "new_issue" });
              }}
              post={postingOf(open.number)}
            />
          )}
        </Match>
        <Match when={openPull()} keyed>
          {(open) => (
            <PullPage
              store={github}
              project={project()!}
              number={open.number}
              sessions={props.sessions}
              backTo={props.openedIn?.title}
              onBack={back}
              onStart={(from) => props.onStart(props.view.projectId, from)}
              onGoToSession={props.onGoToSession}
            />
          )}
        </Match>
        <Match when={props.view.form === "new_issue" && store()} keyed>
          {(from) => (
            <NewIssue
              store={from}
              project={project()!}
              onBack={() => listOf(props.view.kind)}
              onCreated={(link) => (isLocal(link) ? openLocal(link.number) : openItem("issue", link.number))}
            />
          )}
        </Match>
        <Match when={!keptHere() && props.view.form === "new_pull"}>
          <PickSession
            store={github}
            project={project()!}
            sessions={props.sessions}
            onBack={() => listOf("pull")}
            onPick={(sessionId) => show({ kind: "pull", form: { newPull: sessionId } })}
          />
        </Match>
        <Match when={!keptHere() && typeof props.view.form === "object" && props.view.form} keyed>
          {(form) => (
            <NewPull
              store={github}
              project={project()!}
              sessionId={form.newPull}
              session={props.sessions.find((s) => s.id === form.newPull)}
              onBack={() => listOf("pull")}
              onOpen={(link) => openItem("pull", link.number)}
            />
          )}
        </Match>
        <Match when={true}>
          <Head />
          <Strip />
          <Show when={onGithub() && kind() === "issue" && props.view.projectId} keyed>
            {(projectId) => (
              <WorkStrip
                projectId={projectId}
                sessions={props.sessions}
                onOpenIssue={(number) => openItem("issue", number)}
                onGoToSession={props.onGoToSession}
              />
            )}
          </Show>
          <Show when={`${props.view.projectId}\n${kind()}\n${keptHere()}`} keyed>
            <GithubList
              store={store()}
              projectId={props.view.projectId}
              kind={kind()}
              sessions={props.sessions}
              above={props.drafts?.(props.view.projectId)}
              onOpen={(summary) =>
                isLocal(summary) ? openLocal(summary.number) : show({ kind: props.view.kind, open: { kind: summary.kind, number: summary.number } })
              }
              onStartIssues={
                kind() === "issue" && props.onStartIssues !== undefined
                  ? (issues, together) => props.onStartIssues!(props.view.projectId, issues, together)
                  : undefined
              }
              startStep={props.startStep?.(props.view.projectId)}
              leftover={props.leftover}
              onRefresh={() => store().loadCounts(props.view.projectId)}
              openCount={openIn(store(), kind())}
            />
          </Show>
        </Match>
      </Switch>
    </section>
  );
}
