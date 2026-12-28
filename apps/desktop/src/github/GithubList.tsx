import { createEffect, createMemo, createSignal, For, type JSX, on, onCleanup, onMount, Show } from "solid-js";
import { ChatIcon } from "../chat/icons";
import type { GithubKind } from "../protocol/GithubKind";
import type { GithubLink } from "../protocol/GithubLink";
import type { GithubSummary } from "../protocol/GithubSummary";
import type { Session } from "../protocol/Session";
import type { StartFailure } from "../state/app";
import { useNow } from "../state/clock";
import { ago, checksWords, kindWords, stateMark } from "./format";
import { GhIcon } from "./icons";
import { LabelFilter } from "./LabelFilter";
import { issuesOf, sameItem } from "./links";
import { PRIORITIES } from "./lists";
import { Labels, Problem, SkeletonRows } from "./parts";
import type { GithubStore } from "./store";

/** Within this many pixels of the end, the next page is asked for. */
const NEAR_END = 300;
/** A pointer resting this long on a row fetches its item ahead of the click. */
const REST_MS = 100;

/** The session started from or holding the item, by the core's word or by the session's own links. */
export function linkedSession(summary: GithubSummary, sessions: Session[], projectId: string): string | undefined {
  // The core's word is as old as the row, and its session may have been removed since.
  if (sessions.some((s) => s.id === summary.session_id)) return summary.session_id;
  const linked = (s: Session) =>
    summary.kind === "issue" ? issuesOf(s).some((issue) => sameItem(issue, summary)) : s.pull?.number === summary.number;
  const holding = sessions.filter((s) => s.project_id === projectId && linked(s));
  return (holding.find((s) => !s.archived) ?? holding[0])?.id;
}

export function Row(props: {
  summary: GithubSummary;
  inSession: boolean;
  onOpen(): void;
  onRest(): void;
  /** Given while the list can tick its issues. */
  tick?: { on: boolean; locked: boolean; toggle(): void };
  /** What follows the row, such as a button. */
  end?: JSX.Element;
}) {
  const now = useNow();
  const mark = () => stateMark(props.summary);
  let resting: ReturnType<typeof setTimeout> | undefined;
  const stopResting = () => clearTimeout(resting);
  onCleanup(stopResting);
  return (
    <li classList={{ "gh-ticked": props.tick?.on === true }}>
      <button
        type="button"
        class="gh-row"
        onClick={() => props.onOpen()}
        onPointerEnter={() => {
          stopResting();
          resting = setTimeout(() => props.onRest(), REST_MS);
        }}
        onPointerLeave={stopResting}
      >
        <GhIcon name={mark().icon} class={`gh-tone-${mark().tone}`} />
        <span class="gh-row-title">{props.summary.title}</span>
        <span class="gh-row-comments">
          <Show when={props.summary.comments > 0}>
            <GhIcon name="comment" />
            <span aria-label={`${props.summary.comments} comments`}>{props.summary.comments}</span>
          </Show>
        </span>
        <span class="gh-row-meta">
          <span class="gh-mono">#{props.summary.number}</span>
          <span>
            {props.summary.author} · {ago(props.summary.created_ms, now())}
          </span>
          <Show when={props.summary.draft}>
            <span>Draft</span>
          </Show>
          <Labels labels={props.summary.labels} />
          <Show when={props.inSession}>
            <span class="gh-in-session">
              <GhIcon name="term" />
              In a session
            </span>
          </Show>
          <Show when={props.summary.checks}>
            {(checks) => {
              const words = () => checksWords(checks());
              return <span class={`gh-${words().tone}`}>{words().text}</span>;
            }}
          </Show>
        </span>
      </button>
      <Show when={props.tick}>
        {(tick) => (
          <button
            type="button"
            role="checkbox"
            class="gh-tick"
            aria-checked={tick().on}
            aria-label={`Select #${props.summary.number}`}
            title={tick().locked ? "Already in a session" : undefined}
            disabled={tick().locked}
            onClick={() => tick().toggle()}
          >
            <GhIcon name="check" />
          </button>
        )}
      </Show>
      {props.end}
    </li>
  );
}

/** Floats over the foot of `list`, which keeps that much room under its last row. */
function Dock(props: { list: HTMLElement; children: JSX.Element }) {
  let dock!: HTMLDivElement;
  const measure = () => props.list.style.setProperty("--gh-dock-h", `${dock.offsetHeight}px`);
  const observer = new ResizeObserver(measure);
  onMount(() => {
    measure();
    observer.observe(dock);
  });
  onCleanup(() => {
    observer.disconnect();
    props.list.style.removeProperty("--gh-dock-h");
  });
  return (
    <div ref={dock} class="gh-dock">
      {props.children}
    </div>
  );
}

/** One kind of item of one project: search, labels, priority, Open or Closed, and more rows on scroll. */
export function GithubList(props: {
  store: GithubStore;
  projectId: string;
  kind: GithubKind;
  sessions: Session[];
  /** Shown above the open issues, such as the project's draft issues. */
  above?: JSX.Element;
  onOpen(summary: GithubSummary): void;
  onRefresh?(): void;
  /** How many are open, from the counts, which often come before the list. */
  openCount?: number;
  /** Given, the issues can be ticked and started from the list; resolves to the ones that did not start. */
  onStartIssues?(issues: GithubLink[], together: boolean): Promise<StartFailure[]>;
  /** A session a start made but not its first chat, whose issues can be ticked to start again. */
  leftover?(sessionId: string): boolean;
}) {
  const filter = () => props.store.filter(props.projectId, props.kind);
  const list = createMemo(() => props.store.list(props.projectId, props.kind));
  /** Every row on the page, the unfolded low ones too. */
  const rows = () => [...(list()?.items ?? []), ...(list()?.folded?.items ?? [])];
  const narrowed = () => filter().query.trim() !== "" || filter().labels.length > 0;
  // An empty answer already in hand, or counts saying there are none open, show as empty at once
  // rather than as rows still coming.
  const knownEmpty = () => {
    const now = list();
    if (now !== undefined && now.items.length === 0 && now.folded === undefined && now.more === undefined && now.known === true) return true;
    return props.openCount === 0 && !filter().closed && !narrowed();
  };
  const [text, setText] = createSignal(filter().query);
  let listEl!: HTMLDivElement;
  let scroller!: HTMLDivElement;

  // The ticks and the word on their start belong to the project's issues; the pull requests, which
  // show neither, leave them be.
  const ticked = () => (props.onStartIssues === undefined ? [] : props.store.ticked(props.projectId));
  const tickedNumbers = createMemo(() => new Set(ticked().map((summary) => summary.number)));
  const setTicked = (issues: GithubSummary[]) => props.store.setTicked(props.projectId, issues);
  const starting = () => props.store.starting(props.projectId);
  const said = () => (props.onStartIssues === undefined ? undefined : props.store.said(props.projectId));
  const holder = (summary: GithubSummary) => linkedSession(summary, props.sessions, props.projectId);
  const inSession = (summary: GithubSummary) => holder(summary) !== undefined;
  const tickable = (summary: GithubSummary) => {
    const id = holder(summary);
    return id === undefined || props.leftover?.(id) === true;
  };
  const toggle = (summary: GithubSummary) =>
    setTicked(
      tickedNumbers().has(summary.number)
        ? ticked().filter((s) => s.number !== summary.number)
        : [...ticked(), summary],
    );
  const selectAll = () =>
    setTicked([...ticked(), ...rows().filter((s) => !tickedNumbers().has(s.number) && tickable(s))]);
  // An issue that gets a session while ticked, from anywhere else, leaves the ticks. A start from
  // here settles its own once it ends, so the bar holds still while it runs. The list's copy is
  // asked, as the core marks it when the list comes again.
  createEffect(() => {
    if (starting()) return;
    const now = ticked();
    const kept = now.filter((s) => tickable(rows().find((item) => item.number === s.number) ?? s));
    if (kept.length < now.length) setTicked(kept);
  });

  const clear = () => {
    setTicked([]);
    props.store.hush(props.projectId);
  };
  const start = (together: boolean) => {
    if (props.onStartIssues !== undefined) void props.store.startTicked(props.projectId, together, props.onStartIssues);
  };

  onMount(() => {
    props.store.openList(props.projectId, props.kind);
    scroller.scrollTop = props.store.scrollOf(props.projectId, props.kind);
  });

  // A filter's rows take the place of the old ones at once, so the scroll would stay deep in them.
  createEffect(on(filter, () => (scroller.scrollTop = 0), { defer: true }));

  const nearEnd = () => scroller.scrollTop + scroller.clientHeight >= scroller.scrollHeight - NEAR_END;
  // A page too short to scroll could never ask for the next one, so it asks once laid out.
  createEffect(
    on(
      () => [rows().length, list()?.folded?.count],
      () =>
        queueMicrotask(() => {
          // A failure changes the list too, so asking after one would never end.
          if (list()?.more?.state === "failed") return;
          if (scroller.clientHeight > 0 && scroller.scrollHeight <= scroller.clientHeight) props.store.more(props.projectId, props.kind);
        }),
    ),
  );

  const moreProblem = () => {
    const more = list()?.more;
    return more?.state === "failed" ? more.message : undefined;
  };
  const search = (query: string) => props.store.setFilter(props.projectId, props.kind, { ...filter(), query });
  const noPriorities = () => {
    const labels = props.store.meta(props.projectId)?.value?.labels;
    return labels !== undefined && !labels.some((label) => PRIORITIES.includes(label.name));
  };
  const row = (summary: GithubSummary) => (
    <Row
      summary={summary}
      inSession={inSession(summary)}
      onOpen={() => {
        props.store.leaveList(props.projectId, props.kind, scroller.scrollTop);
        props.onOpen(summary);
      }}
      onRest={() => props.store.fetchAhead(props.projectId, summary.kind, summary.number, true)}
      {...(props.onStartIssues === undefined
        ? {}
        : {
            tick: {
              on: tickedNumbers().has(summary.number),
              locked: !tickable(summary),
              toggle: () => toggle(summary),
            },
          })}
    />
  );
  const words = () => kindWords[props.kind];
  const nothing = () => {
    if (narrowed()) return "Nothing matches.";
    return `No ${filter().closed ? "closed" : "open"} ${props.kind === "issue" ? "issues" : "pull requests"}.`;
  };

  return (
    <div
      ref={listEl}
      class="gh-list"
      classList={{ "gh-ticking": ticked().length > 0 }}
      onKeyDown={(event) => {
        if (event.key !== "Escape" || event.defaultPrevented || (ticked().length === 0 && said() === undefined)) return;
        // Escape in the search box is the box's own, to empty it.
        if (event.target instanceof HTMLInputElement) return;
        event.preventDefault();
        clear();
      }}
    >
      <div class="gh-tools">
        <form
          class="gh-search"
          role="search"
          onSubmit={(event) => {
            event.preventDefault();
            search(text());
          }}
        >
          <GhIcon name="search" />
          <input
            type="search"
            aria-label={`Search ${words().many.toLowerCase()}`}
            placeholder={`Search ${words().many.toLowerCase()}`}
            value={text()}
            spellcheck={false}
            onInput={(event) => {
              setText(event.currentTarget.value);
              if (event.currentTarget.value === "" && filter().query !== "") search("");
            }}
          />
        </form>
        <LabelFilter store={props.store} projectId={props.projectId} kind={props.kind} />
        <Show when={props.kind === "issue"}>
          <button
            type="button"
            class="gh-filter-button"
            aria-pressed={filter().priorityFirst}
            title={noPriorities() ? "This project has no priority labels" : list()?.folded === undefined ? "High, medium, low, then the rest" : "High, medium, then the rest"}
            disabled={noPriorities() && !filter().priorityFirst}
            onClick={() =>
              props.store.setFilter(props.projectId, props.kind, { ...filter(), priorityFirst: !filter().priorityFirst })
            }
          >
            <GhIcon name="sort" />
            Priority first
          </button>
        </Show>
        <div class="gh-states" role="group" aria-label="State">
          <button
            type="button"
            aria-pressed={!filter().closed}
            onClick={() => props.store.setFilter(props.projectId, props.kind, { ...filter(), closed: false })}
          >
            Open
          </button>
          <button
            type="button"
            aria-pressed={filter().closed}
            onClick={() => props.store.setFilter(props.projectId, props.kind, { ...filter(), closed: true })}
          >
            Closed
          </button>
        </div>
        <button
          type="button"
          class="gh-icon-button"
          aria-label="Refresh"
          title="Refresh"
          onClick={() => {
            props.store.loadList(props.projectId, props.kind);
            props.store.loadMeta(props.projectId);
            props.onRefresh?.();
          }}
        >
          <GhIcon name="refresh" />
        </button>
      </div>
      <div
        ref={scroller}
        class="gh-items"
        aria-busy={list()?.state === "loading" || list()?.more?.state === "loading"}
        onScroll={() => {
          props.store.saveScroll(props.projectId, props.kind, scroller.scrollTop);
          if (nearEnd()) props.store.more(props.projectId, props.kind);
        }}
      >
        <Show when={props.kind === "issue" && !filter().closed}>{props.above}</Show>
        <Show when={list()} fallback={<Show when={knownEmpty()} fallback={<SkeletonRows count={6} />}><p class="gh-note">{nothing()}</p></Show>}>
          {(now) => (
            <>
              <Show when={now().state === "failed" && now().message}>
                {(message) => <Problem message={message()} onRetry={() => props.store.loadList(props.projectId, props.kind)} />}
              </Show>
              <Show
                when={now().items.length > 0}
                fallback={
                  <Show when={now().folded === undefined && now().more === undefined && (now().state === "ready" || (now().state === "loading" && knownEmpty()))} fallback={<Show when={now().folded === undefined && now().more === undefined && now().state === "loading"}><SkeletonRows count={6} /></Show>}>
                    <p class="gh-note">{nothing()}</p>
                  </Show>
                }
              >
                <ul class="gh-rows" aria-label={words().many}>
                  <For each={now().items}>
                    {row}
                  </For>
                </ul>
              </Show>
              <Show when={now().folded}>
                {(folded) => (
                  <>
                    <button
                      type="button"
                      class="gh-fold"
                      aria-expanded={folded().open}
                      onClick={() => props.store.fold(props.projectId, props.kind, folded().open)}
                    >
                      <ChatIcon name="chevron" />
                      {folded().count}
                      {folded().atLeast ? "+" : ""} rare or waiting
                    </button>
                    <Show when={folded().items.length > 0}>
                      <ul class="gh-rows" aria-label="Rare or waiting">
                        <For each={folded().items}>{row}</For>
                      </ul>
                    </Show>
                  </>
                )}
              </Show>
              <Show when={now().more?.state === "loading"}>
                <SkeletonRows count={2} />
              </Show>
              <Show when={moreProblem()}>
                {(message) => <Problem message={message()} onRetry={() => props.store.more(props.projectId, props.kind)} />}
              </Show>
            </>
          )}
        </Show>
      </div>
      <Show when={said() !== undefined || ticked().length > 0}>
        <Dock list={listEl}>
          <Show when={said()}>
            {(now) => (
              <div class="gh-said" classList={{ "gh-said-problem": now().problem }} role={now().problem ? "alert" : "status"}>
                <span>{now().text}</span>
                <Show when={now().problem}>
                  <button
                    type="button"
                    class="gh-icon-button"
                    aria-label="Dismiss"
                    title="Dismiss"
                    onClick={() => props.store.hush(props.projectId)}
                  >
                    <GhIcon name="cross" />
                  </button>
                </Show>
              </div>
            )}
          </Show>
          <Show when={ticked().length > 0}>
            <div class="gh-startbar" role="toolbar" aria-label="Ticked issues" aria-busy={starting()}>
              <span class="gh-startbar-count">{ticked().length} selected</span>
              <button type="button" class="gh-pill gh-ghost" onClick={selectAll}>
                Select all
              </button>
              <button type="button" class="gh-pill gh-ghost" onClick={clear}>
                Clear
              </button>
              <span class="gh-startbar-line" />
              <Show
                when={ticked().length > 1}
                fallback={
                  <button type="button" class="gh-pill gh-primary" disabled={starting()} onClick={() => start(false)}>
                    <GhIcon name="play" />
                    Start session
                  </button>
                }
              >
                <button type="button" class="gh-pill" disabled={starting()} onClick={() => start(true)}>
                  One session
                </button>
                <button type="button" class="gh-pill gh-primary" disabled={starting()} onClick={() => start(false)}>
                  <GhIcon name="play" />
                  {ticked().length} sessions
                </button>
              </Show>
            </div>
          </Show>
        </Dock>
      </Show>
    </div>
  );
}
