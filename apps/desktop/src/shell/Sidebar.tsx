import { children, createEffect, createMemo, createSignal, createUniqueId, For, type JSX, on, onCleanup, onMount, Show, untrack } from "solid-js";
import type { Afar } from "../devices/hub";
import type { DeviceKind } from "../protocol/DeviceKind";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import type { SessionStatus } from "../protocol/SessionStatus";
import { useNow } from "../state/clock";
import { PullMark, stateWord } from "../drafts/icons";
import { GithubMark } from "../github/icons";
import { refOf } from "../github/links";
import { groupOf, type SessionGroup } from "../state/order";
import { groupSessions, isComingProject, type SessionGroups, statusHere } from "../state/sessions";
import { Icon } from "../ui/Icon";
import { createPixelRatio } from "../ui/pixelRatio";
import { StatusMark } from "../ui/StatusMark";
import { logoPath } from "./logo";
import { prefersReducedMotion } from "./panelMotion";
import { SidebarSky } from "./SidebarSky";
import { createSortable, keepFocus, slideFrom, step } from "./sortable";
import "./Sidebar.css";

type Point = { x: number; y: number };
type Group = SessionGroups["projects"][number];

/** What a folded project's row says for the sessions it hides, most pressing first. */
const hiddenMarks: { status: SessionStatus; label: string }[] = [
  { status: "needs_you", label: "A session needs you" },
  { status: "running", label: "A session is running" },
  { status: "failed", label: "A session failed" },
];
const hiddenFinished = { status: "idle", label: "A session finished" } as const;

/** How long a project's list takes to fold or unfold: the panels' timing. */
export const FOLD_MS = 420;

const sameIds = (a: readonly string[], b: readonly string[]) => a.length === b.length && a.every((id, i) => id === b[i]);
/** Whether two different orders hold the same rows. */
const regrouped = (a: readonly string[], b: readonly string[]) => a.length === b.length && b.every((id) => a.includes(id));

export function Sidebar(props: {
  projects: Project[];
  sessions: Session[];
  selected?: string;
  /** Sessions with a chat the owner has not seen since an alert. */
  unread?: ReadonlySet<string>;
  onSelect(id: string): void;
  onNewSession(projectId: string): void;
  onSessionMenu?(sessionId: string, at: Point): void;
  /** Asks to delete a session, from the mark on one that is safe to remove. */
  onRemoveSession?(sessionId: string): void;
  onProjectMenu?(projectId: string, at: Point): void;
  /** One list's sessions in their new order: a project's, or the pinned. Without it they do not move. */
  onReorderSessions?(sessionIds: string[]): void;
  onReorderProjects?(projectIds: string[]): void;
  onCollapse?(projectId: string, collapsed: boolean): void;
  /** The sidebar's own button, at the end of the brand row. */
  toggle?: JSX.Element;
  /** An icon button after GitHub's, under the brand. */
  action?: JSX.Element;
  /** GitHub's icon button under the brand; `selected` while the GitHub page shows. */
  github?: { selected: boolean; onOpen(): void };
  /** The devices' icon button at the foot; `selected` while the Devices page shows, or the Phone page behind it. */
  devices?: { selected: boolean; onOpen(): void };
  /** What a paired device looks like. */
  deviceKind?(deviceId: string): DeviceKind;
  /** The other device a session runs on. */
  deviceOf?(sessionId: string): Afar | undefined;
  /** The owner's other devices, whose sessions stand under this one's projects. */
  afar?: {
    list: Afar[];
    /** The device a project is only on. */
    onlyOn(projectId: string): Afar | undefined;
    isFolded(deviceId: string): boolean;
    onFold(deviceId: string, folded: boolean): void;
    onNewSession(deviceId: string, at: Point): void;
  };
}) {
  const action = children(() => props.action);
  const groups = createMemo(() => {
    const unread = props.unread;
    return groupSessions(props.projects, props.sessions, (s) => unread?.has(s.id) ?? false, {
      deviceOf: (id) => props.deviceOf?.(id),
      onlyOn: (id) => props.afar?.onlyOn(id),
    });
  });
  const projectNames = createMemo(() => new Map(props.projects.map((p) => [p.id, p.name])));
  const afarSessions = createMemo(() => new Map(groups().devices.map((d) => [d.id, d.sessions])));
  const afarById = createMemo(() => new Map(props.afar?.list.map((device) => [device.id, device])));
  /** Those with something this device's folders do not show. */
  const afarIds = createMemo(
    () => {
      const withProjects = new Set(props.projects.map((p) => props.afar?.onlyOn(p.id)?.id));
      return [...afarById().keys()].filter((id) => afarSessions().has(id) || withProjects.has(id));
    },
    [],
    { equals: sameIds },
  );
  const projectIds = createMemo(() => groups().projects.map((g) => g.project.id), [], { equals: sameIds });
  const groupById = createMemo(() => new Map(groups().projects.map((g) => [g.project.id, g])));
  const now = useNow();
  const [said, setSaid] = createSignal("");
  let saying: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(saying));
  /** The same words again are cleared first, or the live region has nothing new to say. */
  function say(text: string) {
    clearTimeout(saying);
    if (text !== said()) return setSaid(text);
    setSaid("");
    saying = setTimeout(() => setSaid(text), 100);
  }
  let list!: HTMLDivElement;
  const [heldList, setHeldList] = createSignal<HTMLElement>();
  // A move by hand slides its own rows.
  let byHand = false;

  const nameOf = (kind: string, id: string) =>
    kind === "projects" ? groupById().get(id)?.project.name : props.sessions.find((s) => s.id === id)?.title;

  function reorder(kind: string, ids: string[], moved: string) {
    byHand = true;
    if (kind === "projects") props.onReorderProjects?.(ids);
    else props.onReorderSessions?.(ids);
    byHand = false;
    say(`${nameOf(kind, moved) ?? "Moved"}: ${ids.indexOf(moved) + 1} of ${ids.length}.`);
  }

  /** Alt+Up and Alt+Down move the focused row, or the focused folder, one place. */
  function moveKeys(event: KeyboardEvent) {
    if (!event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    const by = event.key === "ArrowUp" ? -1 : event.key === "ArrowDown" ? 1 : 0;
    const own = event.currentTarget as HTMLElement;
    // A folder row moves its project; a session row moves only itself, when it can move at all.
    const item = own.matches(".sidebar-row") ? own : own.closest<HTMLElement>("[data-sort-id]");
    if (by === 0 || item?.dataset.sortId === undefined) return;
    event.preventDefault();
    if (!step(item, by, reorder, prefersReducedMotion())) {
      const kind = item.parentElement?.dataset.sortList ?? "";
      say(`${nameOf(kind, item.dataset.sortId!) ?? "It"} is already ${by < 0 ? "first" : "last"}.`);
    }
  }

  onMount(() => {
    const sortable = createSortable({
      scroller: list,
      reduced: prefersReducedMotion,
      onReorder: reorder,
      onCancel: (kind, id) => say(`${nameOf(kind, id) ?? "It"} put back.`),
      onHold: (held) => {
        byHand = true;
        setHeldList(held);
        byHand = false;
      },
    });
    onCleanup(() => sortable.dispose());
  });

  // A session that stops running with nothing waiting on the owner sends a star across the sky; one
  // that a move stopped did not finish.
  const [shots, setShots] = createSignal(0);
  let running = new Set<string>();
  createEffect(() => {
    const there = props.sessions.filter((s) => s.place === undefined && props.deviceOf?.(s.id)?.away === undefined);
    const finished = there.some((s) => s.status === "idle" && running.has(s.id));
    running = new Set(there.filter((s) => s.status === "running").map((s) => s.id));
    if (finished) setShots((n) => n + 1);
  });

  return (
    <nav class="sidebar" aria-label="Sessions">
      <SidebarSky shots={shots()} />
      <div class="sidebar-top motion-piece" data-drag-region>
        <LogoMark />
        Feresa
        {props.toggle}
      </div>
      <Show when={props.github !== undefined || action() !== undefined}>
        <div class="sidebar-strip motion-piece">
          <Show when={props.github}>
            {(github) => (
              <button
                type="button"
                aria-label="GitHub"
                title="GitHub"
                aria-current={github().selected ? "page" : undefined}
                onClick={() => github().onOpen()}
              >
                <GithubMark />
              </button>
            )}
          </Show>
          {action()}
        </div>
      </Show>
      <div ref={list} class="sidebar-list motion-pieces" data-sort-list="projects">
        <Show when={groups().pinned.length > 0}>
          <Section
            label="Pinned"
            sessions={groups().pinned}
            selected={props.selected}
            unread={props.unread}
            now={now()}
            movable={props.onReorderSessions !== undefined}
            onSelect={props.onSelect}
            onMenu={props.onSessionMenu}
            onRemove={props.onRemoveSession}
            onMoveKeys={moveKeys}
            deviceKind={props.deviceKind}
            deviceOf={props.deviceOf}
          />
        </Show>
        <For each={projectIds()}>
          {(id) => {
            // Kept while the project leaves, so its section can be let go without a gap.
            const group = createMemo<Group>((last) => groupById().get(id) ?? last!);
            return (
              <Section
                label={group().project.name}
                folder={{
                  id,
                  collapsed: group().project.collapsed,
                  movable: props.onReorderProjects !== undefined && !isComingProject(id),
                  onToggle: () => props.onCollapse?.(id, !group().project.collapsed),
                }}
                sessions={group().sessions}
                selected={props.selected}
                unread={props.unread}
                now={now()}
                movable={props.onReorderSessions !== undefined}
                grouped={{ held: heldList(), byHand: () => byHand }}
                onSelect={props.onSelect}
                onMenu={props.onSessionMenu}
                onRemove={props.onRemoveSession}
                onMoveKeys={moveKeys}
                deviceKind={props.deviceKind}
                deviceOf={props.deviceOf}
                add={
                  isComingProject(id)
                    ? undefined
                    : {
                        label: `New session in ${group().project.name}`,
                        onClick: () => props.onNewSession(id),
                      }
                }
                more={
                  props.onProjectMenu === undefined || isComingProject(id)
                    ? undefined
                    : {
                        label: `More for ${group().project.name}`,
                        onClick: (at) => props.onProjectMenu?.(id, at),
                      }
                }
              />
            );
          }}
        </For>
        <For each={afarIds()}>
          {(id) => {
            const device = createMemo<Afar>((last) => afarById().get(id) ?? last!);
            const folded = () => props.afar?.isFolded(id) ?? false;
            return (
              <Section
                label={device().name}
                folder={{
                  id,
                  device: device().kind,
                  collapsed: folded(),
                  movable: false,
                  onToggle: () => props.afar?.onFold(id, !folded()),
                }}
                sessions={afarSessions().get(id) ?? []}
                selected={props.selected}
                unread={props.unread}
                now={now()}
                movable={false}
                grouped={{ held: undefined, byHand: () => byHand }}
                onSelect={props.onSelect}
                onMenu={props.onSessionMenu}
                onRemove={props.onRemoveSession}
                onMoveKeys={moveKeys}
                deviceKind={props.deviceKind}
                deviceOf={props.deviceOf}
                projectOf={(session) => projectNames().get(session.project_id)}
                add={
                  device().away === undefined
                    ? {
                        label: `New session on ${device().name}`,
                        menu: true,
                        onClick: (at) => props.afar?.onNewSession(id, at),
                      }
                    : undefined
                }
              />
            );
          }}
        </For>
      </div>
      <Show when={props.devices}>
        {(devices) => (
          <div class="sidebar-strip sidebar-foot motion-piece">
            <button
              type="button"
              aria-label="Devices"
              title="Devices"
              aria-current={devices().selected ? "page" : undefined}
              onClick={() => devices().onOpen()}
            >
              <Icon name="devices" />
            </button>
          </div>
        )}
      </Show>
      <div class="sidebar-announce" aria-live="polite">
        {said()}
      </div>
    </nav>
  );
}

/** The app's logo in the window's text grey, drawn on whole device pixels: about 24 px. */
function LogoMark() {
  const ratio = createPixelRatio();
  const size = () => Math.round(24 * ratio());
  return (
    <svg
      class="sidebar-mark"
      viewBox="0 0 48 48"
      style={{ width: `${size() / ratio()}px`, height: `${size() / ratio()}px` }}
      aria-hidden="true"
      fill="var(--text)"
    >
      <path d={logoPath(size())} />
    </svg>
  );
}

/** Whether a project's list is still easing open or shut; while it moves, it is clipped. */
function createFold(collapsed: () => boolean) {
  const [moving, setMoving] = createSignal(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  createEffect(
    on(
      collapsed,
      () => {
        clearTimeout(timer);
        if (prefersReducedMotion()) return setMoving(false);
        setMoving(true);
        timer = setTimeout(() => setMoving(false), FOLD_MS);
      },
      { defer: true },
    ),
  );
  onCleanup(() => clearTimeout(timer));
  return moving;
}

function Section(props: {
  label: string;
  /** A project's own section, or another `device`'s: its first row folds the others away, and a project's moves whole. */
  folder?: { id: string; device?: DeviceKind; collapsed: boolean; movable: boolean; onToggle(): void };
  sessions: Session[];
  selected?: string;
  unread?: ReadonlySet<string>;
  now: number;
  movable: boolean;
  /** Its rows are sorted by status: the list a row is held in now, and whether the owner is moving one. */
  grouped?: { held: HTMLElement | undefined; byHand(): boolean };
  onSelect(id: string): void;
  onMenu?(sessionId: string, at: Point): void;
  onRemove?(sessionId: string): void;
  onMoveKeys(event: KeyboardEvent): void;
  deviceKind?(deviceId: string): DeviceKind;
  deviceOf?(sessionId: string): Afar | undefined;
  /** Names a session's project where the section does not. */
  projectOf?(session: Session): string | undefined;
  add?: { label: string; menu?: boolean; onClick(at: Point): void };
  more?: { label: string; onClick(at: Point): void };
}) {
  const headingId = createUniqueId();
  const rowsId = createUniqueId();
  let rows: HTMLDivElement | undefined;
  let settle: (() => void) | undefined;
  const collapsed = () => props.folder?.collapsed === true;
  const ids = createMemo<string[]>(
    (last) => {
      const next = props.sessions.map((s) => s.id);
      // A held row was measured among the others, so they keep their places until it lands.
      if (rows !== undefined && props.grouped?.held === rows) return last;
      if (sameIds(last, next)) return last;
      // The rows are still where they were; the effect below runs once they have moved.
      if (rows !== undefined && regrouped(last, next)) {
        const refocus = keepFocus();
        const still = props.grouped?.byHand() !== false || untrack(collapsed) || prefersReducedMotion();
        const slide = slideFrom([...rows.children] as HTMLElement[], still);
        settle = () => {
          slide();
          refocus();
        };
      }
      return next;
    },
    [],
    { equals: sameIds },
  );
  createEffect(
    on(ids, () => {
      settle?.();
      settle = undefined;
    }),
  );
  const byId = createMemo(() => new Map(props.sessions.map((s) => [s.id, s])));
  const folding = createFold(collapsed);
  // Folded away, nothing about its sessions may hide: the most pressing status, whether any is
  // unread, and whether the session in front is among them.
  const hidden = createMemo(() => {
    if (!collapsed()) return undefined;
    const reached = props.sessions.filter((s) => props.deviceOf?.(s.id)?.away === undefined);
    const statuses = new Set(reached.map(statusHere));
    const unread = reached.some((s) => props.unread?.has(s.id));
    return {
      mark: hiddenMarks.find((m) => statuses.has(m.status)) ?? (unread ? hiddenFinished : undefined),
      unread,
      current: props.sessions.some((s) => s.id === props.selected),
    };
  });

  const title = () => (
    <>
      <Show when={props.folder}>
        {(folder) => (
          <span class="sidebar-folder">
            <Icon name={folder().device ?? (folder().collapsed ? "folder" : "folder-open")} />
          </span>
        )}
      </Show>
      <span class="sidebar-section-name">{props.label}</span> <span class="sidebar-count">{props.sessions.length}</span>
    </>
  );

  return (
    <section
      class="sidebar-section"
      classList={{
        "sidebar-project": props.folder !== undefined,
        "sidebar-device": props.folder?.device !== undefined,
        "sidebar-folder-current": hidden()?.current,
      }}
      data-sort-id={props.folder?.movable ? props.folder.id : undefined}
    >
      <div class="sidebar-section-header" data-sort-handle={props.folder?.movable ? "" : undefined}>
        <h2 id={headingId} class="sidebar-section-title">
          <Show when={props.folder} fallback={title()}>
            {(folder) => (
              <button
                type="button"
                class="sidebar-folder-toggle"
                aria-expanded={!folder().collapsed}
                aria-controls={props.sessions.length > 0 ? rowsId : undefined}
                aria-keyshortcuts={folder().movable ? "Alt+ArrowUp Alt+ArrowDown" : undefined}
                onClick={() => folder().onToggle()}
                onKeyDown={(event) => props.onMoveKeys(event)}
              >
                {title()}
                <Show when={hidden()?.mark}>
                  {(mark) => (
                    <>
                      {" "}
                      <StatusMark status={mark().status} unread={hidden()?.unread} label={mark().label} />
                    </>
                  )}
                </Show>
              </button>
            )}
          </Show>
        </h2>
        <div class="sidebar-section-actions" data-sort-ignore>
          <Show when={props.more}>
            {(more) => (
              <button
                type="button"
                class="sidebar-add"
                aria-label={more().label}
                aria-haspopup="menu"
                onClick={(event) => more().onClick(under(event.currentTarget))}
              >
                <svg class="icon" viewBox="0 0 24 24" aria-hidden="true">
                  <circle cx="6" cy="12" r="1.2" />
                  <circle cx="12" cy="12" r="1.2" />
                  <circle cx="18" cy="12" r="1.2" />
                </svg>
              </button>
            )}
          </Show>
          <Show when={props.add}>
            {(add) => (
              <button
                type="button"
                class="sidebar-add"
                aria-label={add().label}
                aria-haspopup={add().menu ? "menu" : undefined}
                onClick={(event) => add().onClick(under(event.currentTarget))}
              >
                <Icon name="plus" small />
              </button>
            )}
          </Show>
        </div>
      </div>
      {/* An empty project shows its header only: a listbox with no options is announced as broken. */}
      <Show when={props.sessions.length > 0}>
        <div
          class="sidebar-fold"
          data-open={collapsed() ? undefined : ""}
          data-moving={folding() ? "" : undefined}
          inert={collapsed()}
        >
          <div ref={rows} id={rowsId} class="sidebar-rows" role="listbox" aria-labelledby={headingId} data-sort-list="sessions">
            <For each={ids()}>
              {(id, index) => {
                const session = createMemo<Session>((last) => byId().get(id) ?? last!);
                const afar = createMemo(() => props.deviceOf?.(id));
                return (
                  <Row
                    session={session()}
                    index={index()}
                    selected={id === props.selected}
                    unread={props.unread?.has(id) ?? false}
                    now={props.now}
                    movable={props.movable && afar() === undefined}
                    afar={afar()}
                    project={props.projectOf?.(session())}
                    group={props.grouped ? groupOf(statusHere(session()), props.unread?.has(id) ?? false) : undefined}
                    onSelect={props.onSelect}
                    onMenu={props.onMenu}
                    onRemove={props.onRemove}
                    onMoveKeys={props.onMoveKeys}
                    deviceKind={props.deviceKind}
                  />
                );
              }}
            </For>
          </div>
        </div>
      </Show>
    </section>
  );
}

function Row(props: {
  session: Session;
  /** Its place in the list, which staggers the rows as a folded list opens. */
  index: number;
  selected: boolean;
  unread: boolean;
  now: number;
  movable: boolean;
  afar?: Afar;
  /** Its project's name, in place of the device its section names. */
  project?: string;
  group?: SessionGroup;
  onSelect(id: string): void;
  onMenu?(sessionId: string, at: Point): void;
  onRemove?(sessionId: string): void;
  onMoveKeys(event: KeyboardEvent): void;
  deviceKind?(deviceId: string): DeviceKind;
}) {
  /** The device the session is on or comes from, which its row shows in place of a status. */
  const device = () => {
    const place = props.session.place;
    return place?.type === "moved" || place?.type === "arriving" ? place : undefined;
  };
  const away = () => props.afar?.away;
  const where = () => {
    if (away() !== undefined) return away();
    const place = props.session.place;
    if (place?.type === "moving") return `Moving to ${place.device}`;
    if (place?.type === "moved") return `Moved to ${place.device}`;
    if (place?.type === "arriving") return `Arriving from ${place.device}`;
    return props.session.branch ?? folderName(props.session.workdir);
  };
  // The spaces between the parts are not drawn (grid items) but keep the row's spoken name readable.
  return (
    <button
      type="button"
      role="option"
      class="sidebar-row"
      classList={{ "sidebar-row-selected": props.selected, "sidebar-row-moved": props.session.place?.type === "moved" || away() !== undefined }}
      style={{ "--i": Math.min(props.index, 8) }}
      aria-selected={props.selected}
      aria-keyshortcuts={props.movable ? "Alt+ArrowUp Alt+ArrowDown" : undefined}
      data-sort-id={props.movable ? props.session.id : undefined}
      data-sort-group={props.group}
      data-sort-handle={props.movable ? "" : undefined}
      onClick={() => props.onSelect(props.session.id)}
      onKeyDown={(event) => props.onMoveKeys(event)}
      onContextMenu={(event) => {
        if (props.onMenu === undefined) return;
        event.preventDefault();
        // The context-menu key gives no pointer position, so the menu opens at the row instead.
        const box = event.currentTarget.getBoundingClientRect();
        const fromKey = event.clientX === 0 && event.clientY === 0;
        props.onMenu(
          props.session.id,
          fromKey ? { x: box.left + 12, y: box.bottom } : { x: event.clientX, y: event.clientY },
        );
      }}
    >
      <Show
        when={device()}
        fallback={
          <StatusMark
            status={away() === undefined ? statusHere(props.session) : "idle"}
            unread={props.unread && away() === undefined}
            label={props.session.place === undefined ? undefined : "Moving"}
          />
        }
      >
        {(place) => <Icon name={props.deviceKind?.(place().device_id) ?? "desktop"} />}
      </Show>{" "}
      <span class="sidebar-row-title" data-truncate>
        {props.session.title}
        <Show when={refOf(props.session)}>{(ref) => <span class="sidebar-row-ref"> {ref()}</span>}</Show>
      </span>{" "}
      <Show
        when={props.session.safe_to_remove}
        fallback={
          <time class="sidebar-row-age" dateTime={new Date(props.session.updated_ms).toISOString()}>
            {age(props.session.updated_ms, props.now)}
          </time>
        }
      >
        {/* The row is a button already; from the keyboard, its menu has the same. */}
        <span
          class="sidebar-row-bin"
          role="img"
          aria-label="Safe to remove"
          title="Safe to remove"
          data-sort-ignore
          onClick={(event) => {
            event.stopPropagation();
            props.onRemove?.(props.session.id);
          }}
        >
          <Icon name="bin" />
        </span>
      </Show>{" "}
      <span class="sidebar-row-place">
        <Show
          when={props.project}
          fallback={
            <Show when={props.afar}>
              {(device) => (
                <>
                  <span class="sidebar-row-device">
                    <Icon name={device().kind} />
                    <Show when={away() === undefined}>{device().name}</Show>
                  </span>{" "}
                </>
              )}
            </Show>
          }
        >
          {(name) => (
            <>
              <span class="sidebar-row-project" data-truncate>
                {name()}
              </span>{" "}
            </>
          )}
        </Show>
        <span class="sidebar-row-branch" data-truncate>
          {where()}
        </span>
        <Show when={props.session.pull}>
          {(pull) => (
            <>
              {" "}
              <span class="sidebar-row-pull">
                <PullMark
                  state={pull().state ?? "open"}
                  muted={pull().state === undefined}
                  label={pull().state === undefined ? "Pull request" : `${stateWord(pull().state!)} pull request`}
                />
                {`#${pull().number}`}
              </span>
            </>
          )}
        </Show>
      </span>
    </button>
  );
}

/** Where a menu opens under its button. */
function under(button: HTMLElement): Point {
  const box = button.getBoundingClientRect();
  return { x: box.left, y: box.bottom + 4 };
}

function age(ms: number, now: number): string {
  const minutes = Math.floor((now - ms) / 60_000);
  if (minutes < 1) return "now";
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours}h`;
  const days = Math.floor(hours / 24);
  return days < 7 ? `${days}d` : `${Math.floor(days / 7)}w`;
}

function folderName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}
