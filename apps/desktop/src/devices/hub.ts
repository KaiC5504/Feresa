import { type Accessor, batch, createEffect, createMemo, createRoot, createSignal, on, onCleanup } from "solid-js";
import { type Connection, RpcFailure } from "../client/connection";
import { onEvent } from "../client/watch";
import { losingIn, lostIn, lostWithBranch, nameOf } from "../flows/losses";
import type { DeleteCheck } from "../protocol/DeleteCheck";
import type { Device } from "../protocol/Device";
import type { DeviceKind } from "../protocol/DeviceKind";
import type { Move } from "../protocol/Move";
import type { Events, Methods } from "../protocol/methods";
import type { Project } from "../protocol/Project";
import { applyEvent } from "../protocol/reduce";
import type { Session } from "../protocol/Session";
import type { SessionDeleted } from "../protocol/SessionDeleted";
import type { SessionDeleteParams } from "../protocol/SessionDeleteParams";
import type { Terminal } from "../protocol/Terminal";
import type { Thread } from "../protocol/Thread";
import type { ThreadSnapshot } from "../protocol/ThreadSnapshot";
import type { ThreadState } from "../protocol/ThreadState";
import { type HereLoss, holdSends, messageOf } from "../state/app";
import { getOrMake, withItem, withMember } from "../state/collections";
import { createJournal, mergeReply } from "../state/journal";
import { byPosition } from "../state/order";
import { withoutChats } from "../state/projects";
import { readStored, writeStored } from "../state/stored";

/** A connection to another device's core, which comes over the link of this one's. */
export type Dialed = Connection & {
  lastError: Accessor<string | undefined>;
  /** It needs an update first, on one side or the other. */
  refused: Accessor<boolean>;
  close(): void;
};
export type Dial = (deviceId: string) => Dialed;

/** One of the owner's other devices, as its sessions show it. */
export type Afar = {
  id: string;
  name: string;
  kind: DeviceKind;
  /** Why nothing can be done with its sessions now; what the window last knew of them stays. */
  away?: string;
};

const KEPT_KEY = "feresa.afar.";
const ICONS_KEY = "feresa.afarIcons.";
const FOLDED_KEY = "feresa.afarFolded";
const KEEP_AFTER_MS = 1_000;
/** A connection that drops and comes back sooner than this greys nothing. */
const AWAY_AFTER_MS = 3_000;
/** How many chats of a device stay readable while it is away. */
const CHATS_KEPT = 20;

type Kept = { projects: Project[]; sessions: Session[] };
/** By project. They are kept apart from the lists, which are written again at every change of a session. */
type Icons = Record<string, string>;

/** What the window last knew of a device. */
function readKept(deviceId: string): Kept | undefined {
  const kept = readStored<Kept | undefined>(KEPT_KEY + deviceId, undefined);
  const icons = readStored<Icons>(ICONS_KEY + deviceId, {});
  return kept && { ...kept, projects: kept.projects.map((p) => (icons[p.id] === undefined ? p : { ...p, icon: icons[p.id] })) };
}

function forgetKept(deviceId: string) {
  localStorage.removeItem(KEPT_KEY + deviceId);
  localStorage.removeItem(ICONS_KEY + deviceId);
}
type Params = Record<string, unknown>;

/** Told only by the device that has the session. */
const OF_SESSIONS = ["thread.changed", "thread.alert", "terminal.changed"] as const;
/**
 * Passed on whichever device tells it: each names something only one device has, but for a kept issue,
 * where a project on both only has this device's issue of that number read again.
 */
const AS_TOLD = ["terminal.removed", "github.issue_so_far", "local_issues.changed"] as const;
const MERGED: ReadonlySet<keyof Events> = new Set<keyof Events>([
  ...OF_SESSIONS,
  ...AS_TOLD,
  "move.changed",
  "session.changed",
  "session.removed",
  "project.changed",
  "project.removed",
]);
/** What a view of a session on another device hears. */
const PASSED: (keyof Events)[] = [
  ...MERGED,
  "thread.event",
  "terminal.output",
  "programs.changed",
  "draft.changed",
  "skill.changed",
  "project.proposal_changed",
];

const repoOf = ({ github }: Project) => github && `${github.owner}/${github.repo}`.toLowerCase();

/** The project among `all` that is the same one on another device. */
function sameProject(shown: Project[], project: Project): Project | undefined {
  if (project.chats) return shown.find((p) => p.chats);
  const all = withoutChats(shown);
  const repo = repoOf(project);
  const name = project.name.toLowerCase();
  return (
    all.find((p) => p.id === project.id) ??
    all.find((p) => repo !== undefined && repoOf(p) === repo) ??
    all.find((p) => (repo === undefined || repoOf(p) === undefined) && p.name.toLowerCase() === name)
  );
}

function createSpeaker() {
  const handlers = new Map<keyof Events, Set<(data: never) => void>>();
  return {
    on<E extends keyof Events>(event: E, handler: (data: Events[E]) => void) {
      const set = getOrMake(handlers, event, () => new Set());
      set.add(handler);
      return () => void set.delete(handler);
    },
    say<E extends keyof Events>(event: E, data: Events[E]) {
      for (const handler of [...(handlers.get(event) ?? [])]) {
        try {
          (handler as (data: Events[E]) => void)(data);
        } catch (error) {
          console.error(`a handler for ${event} failed`, error);
        }
      }
    },
  };
}

/** One device's projects and sessions, as its core lists them and then tells of their changes. */
function createLists(kept: Kept = { projects: [], sessions: [] }) {
  const lists = { ...kept };
  const journal = createJournal();
  return {
    lists,
    async load(conn: Connection) {
      const mark = journal.now();
      const [projects, sessions] = await Promise.all([
        conn.request("project.list", {}),
        conn.request("session.list", {}),
      ]);
      const touched = journal.since(mark);
      lists.projects = mergeReply(lists.projects, projects, touched);
      lists.sessions = mergeReply(lists.sessions, sessions, touched);
    },
    /** Follows the connection's changes for as long as the owner of this lives, telling after each. */
    follow(conn: Connection, changed: () => void) {
      onEvent(conn, "project.changed", (project) => {
        journal.touch(project.id);
        lists.projects = withItem(lists.projects, project);
        changed();
      });
      onEvent(conn, "project.removed", ({ project_id }) => {
        journal.touch(project_id);
        lists.projects = lists.projects.filter((p) => p.id !== project_id);
        // The core sends no events for a removed project's sessions.
        for (const session of lists.sessions) if (session.project_id === project_id) journal.touch(session.id);
        lists.sessions = lists.sessions.filter((s) => s.project_id !== project_id);
        changed();
      });
      onEvent(conn, "session.changed", (session) => {
        journal.touch(session.id);
        lists.sessions = withItem(lists.sessions, session);
        changed();
      });
      onEvent(conn, "session.removed", ({ session_id }) => {
        journal.touch(session_id);
        lists.sessions = lists.sessions.filter((s) => s.id !== session_id);
        changed();
      });
    },
  };
}

type IdOf = (deviceId: string, projectId: string) => string;

/** One paired device: its connection while it is on, and what the window last knew of it. */
function createFar(
  first: Device,
  dial: Dial,
  told: {
    changed(): void;
    /** Its core answers, for the first time or again. */
    back(deviceId: string): void;
    /** The id this window uses for a project of the device, and the other way around. */
    shownId: IdOf;
    ownId: IdOf;
  },
) {
  return createRoot((dispose) => {
    const { id } = first;
    const [device, setDevice] = createSignal(first);
    const [dialed, setDialed] = createSignal<Dialed>();
    const { lists, load, follow } = createLists(readKept(id));
    const speaker = createSpeaker();
    /** The session of each chat and terminal it has told of. */
    const sessions = new Map<string, string>();
    const note = (one: Thread | Terminal) => sessions.set(one.id, one.session_id);
    /** Its last lists of a session's chats and terminals. */
    const inSession = new Map<string, unknown>();
    const chats = new Map<string, { snapshot: ThreadSnapshot; state: ThreadState }>();

    // Another build may take the connection that this one refused.
    const reached = createMemo(() => (device().online ? `on ${device().built_ms ?? ""}` : undefined));
    createEffect(
      on(reached, (on) => {
        if (on === undefined) return;
        const link = dial(id);
        // Cleanups run last first, so nothing hears the connection any more when it closes.
        onCleanup(() => {
          setDialed();
          link.close();
        });
        subscribe(link);
        setDialed(() => link);
      }),
    );

    const [silent, setSilent] = createSignal(false);
    const failing = createMemo(() => {
      const link = dialed();
      return link !== undefined && link.state() !== "open" && link.lastError() !== undefined;
    });
    createEffect(() => {
      if (!failing()) return void setSilent(false);
      const timer = setTimeout(() => setSilent(true), AWAY_AFTER_MS);
      onCleanup(() => clearTimeout(timer));
    });
    const away = createMemo(() => {
      const { name, online } = device();
      // It can be on a moment before it is dialed, and until then nothing can be asked of it.
      if (!online || dialed() === undefined) return `${name} is off`;
      if (dialed()?.refused()) return `Update Feresa on ${name}`;
      return silent() ? `${name} does not answer` : undefined;
    });
    createEffect(on(away, () => told.changed(), { defer: true }));

    function mapped<T>(value: T, idOf: IdOf): T {
      if (Array.isArray(value)) return value.map((item) => mapped(item, idOf)) as T;
      if (typeof value !== "object" || value === null || !("project_id" in value)) return value;
      return typeof value.project_id === "string" ? { ...value, project_id: idOf(id, value.project_id) } : value;
    }

    const iconsOf = () => JSON.stringify(Object.fromEntries(lists.projects.flatMap((p) => (p.icon === undefined ? [] : [[p.id, p.icon]]))));
    let iconsKept = iconsOf();
    let keeping: ReturnType<typeof setTimeout> | undefined;
    onCleanup(() => clearTimeout(keeping));
    function changed() {
      clearTimeout(keeping);
      keeping = setTimeout(() => {
        const projects = lists.projects.map((p) => ({ ...p, icon: undefined }));
        const kept: Kept = { projects, sessions: lists.sessions.filter((s) => !s.archived) };
        writeStored(KEPT_KEY + id, JSON.stringify(kept));
        const icons = iconsOf();
        if (icons === iconsKept) return;
        iconsKept = icons;
        writeStored(ICONS_KEY + id, icons);
      }, KEEP_AFTER_MS);
      told.changed();
    }

    function noteEvent<E extends keyof Events>(event: E, data: Events[E]) {
      if (event === "thread.changed" || event === "terminal.changed") note(data as Thread | Terminal);
      else if (event === "thread.alert") {
        const { thread_id, session_id } = data as Events["thread.alert"];
        sessions.set(thread_id, session_id);
      } else if (event === "thread.event") {
        const { thread_id, seq, event: change } = data as Events["thread.event"];
        const chat = chats.get(thread_id);
        if (chat === undefined || seq <= chat.state.seq) return;
        // Copied, as the chat on screen adds to the same objects.
        if (applyEvent(chat.state, seq, structuredClone(change)) !== "ok") chats.delete(thread_id);
      }
    }

    function subscribe(link: Dialed) {
      follow(link, changed);
      for (const event of PASSED)
        onEvent(link, event, (data) => {
          noteEvent(event, data);
          speaker.say(event, mapped(data, told.shownId));
        });
      createEffect(
        on(link.state, (state) => {
          if (state !== "open") return;
          load(link).then(
            () => {
              changed();
              told.back(id);
            },
            // It dropped again; the lists are read the next time it opens.
            () => {},
          );
        }),
      );
    }

    function noteReply(method: keyof Methods, params: Params, reply: unknown) {
      if (method === "thread.list" || method === "terminal.list") {
        inSession.set(`${method} ${params.session_id}`, reply);
        (reply as (Thread | Terminal)[]).forEach(note);
      } else if (method === "thread.create" || method === "thread.fork" || method === "terminal.create") {
        note(reply as Thread | Terminal);
      } else if (method === "thread.open") {
        const snapshot = structuredClone(reply as ThreadSnapshot);
        const { seq, items, meta, thread } = snapshot;
        chats.delete(thread.id);
        chats.set(thread.id, { snapshot, state: { seq, items, meta, status: thread.status } });
        for (const oldest of [...chats.keys()].slice(0, -CHATS_KEPT)) chats.delete(oldest);
      }
    }

    function lastKnown(method: keyof Methods, params: Params): unknown {
      const chat = method === "thread.open" ? chats.get(params.thread_id as string) : undefined;
      if (chat === undefined) return inSession.get(`${method} ${params.session_id}`);
      const { snapshot, state } = chat;
      return structuredClone({ ...snapshot, ...state, thread: { ...snapshot.thread, status: state.status } });
    }

    const raw: Connection = {
      state: () => dialed()?.state() ?? "closed",
      on: speaker.on,
      async request(method, params) {
        const why = away();
        const link = dialed();
        if (why !== undefined || link === undefined) {
          const known = lastKnown(method, params as Params);
          if (known === undefined) throw new Error(`${why ?? `${device().name} is off`}.`);
          return known as never;
        }
        const reply = await link.request(method, mapped(params, told.ownId));
        noteReply(method, params as Params, reply);
        return mapped(reply, told.shownId);
      },
    };

    return {
      id,
      lists,
      device,
      setDevice,
      away,
      conn: holdSends(raw, () => device().name),
      sessionOf: (threadOrTerminalId: string) => sessions.get(threadOrTerminalId),
      dispose,
    };
  });
}

type Far = ReturnType<typeof createFar>;

/** A session as the window lists it, and as its core said it. */
type Shown = { session: Session; from: string | undefined; source: Session };
type View = {
  projects: Map<string, Project>;
  sessions: Map<string, Shown>;
  /** The projects not on this device, each with the device it is on. */
  only: Map<string, string>;
  /** By device, the id this window uses for each of its projects. */
  ids: Map<string, Map<string, string>>;
};

const emptyView = (): View => ({ projects: new Map(), sessions: new Map(), only: new Map(), ids: new Map() });

function same<T extends object>(a: T, b: T): boolean {
  const keys = new Set([...Object.keys(a), ...Object.keys(b)]) as Set<keyof T>;
  return [...keys].every((key) => a[key] === b[key]);
}

export type Hub = ReturnType<typeof joinCores>;

/** Without `dial` the window knows only its own core. Call inside a reactive root. */
export function createHub(local: Connection, dial?: Dial): Hub {
  if (dial !== undefined) return joinCores(local, dial);
  return {
    conn: local,
    deviceOf: () => undefined,
    device: () => undefined,
    movedTo: () => undefined,
    checkHere: async () => undefined,
    branchHere: () => undefined,
    deleteSession: (params) => local.request("session.delete", params),
    connectionTo: () => undefined,
    projectOn: () => undefined,
    onlyOn: () => undefined,
    partOf: () => undefined,
    isFolded: () => false,
    fold: () => {},
    onReread: () => () => {},
  };
}

/**
 * One connection for the whole window: this device's core, with the sessions of its paired devices
 * among its own. What names a session, chat, terminal or project goes to the device that has it.
 */
function joinCores(local: Connection, dial: Dial) {
  const own = createLists();
  const [fars, setFars] = createSignal<ReadonlyMap<string, Far>>(new Map());
  const [view, setView] = createSignal(emptyView());
  const speaker = createSpeaker();
  const rereads = new Set<(sessionIds: string[]) => void>();
  const [folded, setFolded] = createSignal<ReadonlySet<string>>(new Set(readStored<string[]>(FOLDED_KEY, [])));
  let ready = false;

  function look(): View {
    const before = view();
    const next = emptyView();
    const shown = [...own.lists.projects];
    /** Another device's icon for a project that has none where it is shown from. */
    const icons = new Map<string, string>();
    let last = Math.max(0, ...shown.map((p) => p.position));
    for (const far of fars().values()) {
      const ids = new Map<string, string>();
      next.ids.set(far.id, ids);
      for (const project of [...far.lists.projects].sort(byPosition)) {
        const known = sameProject(shown, project);
        ids.set(project.id, known?.id ?? project.id);
        if (known !== undefined) {
          if (project.icon !== undefined && !icons.has(known.id)) icons.set(known.id, project.icon);
          continue;
        }
        const added = { ...project, position: ++last };
        const was = before.projects.get(project.id);
        shown.push(was !== undefined && same(was, added) ? was : added);
        next.only.set(project.id, far.id);
      }
    }
    for (const project of shown) {
      const icon = project.icon ?? icons.get(project.id);
      if (icon === project.icon) {
        next.projects.set(project.id, project);
        continue;
      }
      const was = before.projects.get(project.id);
      const shared = { ...project, icon };
      next.projects.set(project.id, was !== undefined && same(was, shared) ? was : shared);
    }

    for (const session of own.lists.sessions) next.sessions.set(session.id, { session, from: undefined, source: session });
    for (const far of fars().values()) {
      for (const source of far.lists.sessions) {
        if (source.place?.type === "moved" || source.place?.type === "arriving") continue;
        const other = next.sessions.get(source.id);
        // What is left of it here says where it went, and offers to use it here again.
        if (other !== undefined && other.from === undefined && (other.session.place?.type !== "moved" || far.away() !== undefined))
          continue;
        if (other?.from !== undefined && fars().get(other.from)?.away() === undefined) continue;
        const project_id = next.ids.get(far.id)?.get(source.project_id) ?? source.project_id;
        const session = { ...source, project_id };
        const was = before.sessions.get(source.id);
        const kept = was?.from === far.id && was.source === source && same(was.session, session);
        next.sessions.set(source.id, kept ? was : { session, from: far.id, source });
      }
    }
    return next;
  }

  function askAgain(ids: string[]) {
    if (ids.length > 0) for (const handler of rereads) handler(ids);
  }

  function recompute() {
    if (!ready) return;
    const before = view();
    const next = look();
    const reread: string[] = [];
    batch(() => {
      setView(next);
      for (const [id, project] of next.projects)
        if (before.projects.get(id) !== project) speaker.say("project.changed", project);
      for (const [id, { session, from }] of next.sessions) {
        const was = before.sessions.get(id);
        if (was?.session !== session) speaker.say("session.changed", session);
        if (was !== undefined && was.from !== from) reread.push(id);
      }
      for (const id of before.sessions.keys())
        if (!next.sessions.has(id)) speaker.say("session.removed", { session_id: id });
      for (const id of before.projects.keys())
        if (!next.projects.has(id)) speaker.say("project.removed", { project_id: id });
    });
    askAgain(reread);
  }

  const projectOn = (deviceId: string, projectId: string) => {
    for (const [id, shown] of view().ids.get(deviceId) ?? []) if (shown === projectId) return id;
    return undefined;
  };

  /** A session's move is told by the device it leaves, until this one knows of it itself. */
  const leavesFrom = (far: Far, move: Move) =>
    move.arriving === undefined && view().sessions.get(move.session_id)?.from === far.id;

  function meet(device: Device): Far {
    const far = createFar(device, dial, {
      changed: recompute,
      back: (deviceId) => askAgain([...view().sessions].flatMap(([id, { from }]) => (from === deviceId ? [id] : []))),
      shownId: (deviceId, id) => view().ids.get(deviceId)?.get(id) ?? id,
      ownId: (deviceId, id) => projectOn(deviceId, id) ?? id,
    });
    for (const event of OF_SESSIONS)
      far.conn.on(event, (data) => {
        if (view().sessions.get(data.session_id)?.from === far.id) speaker.say(event, data);
      });
    for (const event of AS_TOLD) far.conn.on(event, (data) => speaker.say(event, data));
    far.conn.on("move.changed", (move) => {
      if (leavesFrom(far, move)) speaker.say("move.changed", move);
    });
    return far;
  }

  function keepDevices(devices: Device[]) {
    const known = new Map(fars());
    for (const device of devices) {
      const far = known.get(device.id);
      if (far !== undefined) far.setDevice(device);
      else known.set(device.id, meet(device));
    }
    for (const [id, far] of known) {
      if (devices.some((d) => d.id === id)) continue;
      known.delete(id);
      far.dispose();
      forgetKept(id);
    }
    if (known.size === fars().size && [...known.keys()].every((id) => fars().has(id))) return;
    setFars(known);
    recompute();
  }

  own.follow(local, recompute);
  for (const event of OF_SESSIONS)
    onEvent(local, event, (data) => {
      if (view().sessions.get(data.session_id)?.from === undefined) speaker.say(event, data);
    });
  for (const event of [...AS_TOLD, "move.changed"] as const) onEvent(local, event, (data) => speaker.say(event, data));
  let heard = 0;
  onEvent(local, "devices.changed", ({ devices }) => {
    heard += 1;
    keepDevices(devices);
  });
  onCleanup(() => {
    for (const far of fars().values()) far.dispose();
  });

  async function listDevices() {
    const mark = heard;
    // Without the list only what is here shows, until the devices change or the core connects again.
    const reply = await local.request("device.list", {}).catch(() => undefined);
    if (reply !== undefined && heard === mark) keepDevices(reply.devices);
  }

  let loading: Promise<void> | undefined;
  /** Reads this device's lists anew, for the window's list with the other devices' among them. */
  function load(): Promise<void> {
    loading ??= Promise.all([own.load(local), listDevices()])
      .then(() => {
        ready = true;
        recompute();
      })
      .finally(() => {
        loading = undefined;
      });
    return loading;
  }

  function afar(deviceId: string | undefined): Afar | undefined {
    const far = deviceId === undefined ? undefined : fars().get(deviceId);
    if (far === undefined) return undefined;
    const { name, kind } = far.device();
    return { id: far.id, name, kind, away: far.away() };
  }

  /** The other device a request is for; undefined for this one. */
  function farFor({ session_id, thread_id, terminal_id, project_id }: Params): Far | undefined {
    const { sessions, only } = view();
    if (typeof session_id === "string") return fars().get(sessions.get(session_id)?.from ?? "");
    const inside = typeof thread_id === "string" ? thread_id : terminal_id;
    if (typeof inside === "string")
      // The chats of a session that moved are known on both sides.
      return [...fars().values()].find((far) => sessions.get(far.sessionOf(inside) ?? "")?.from === far.id);
    return typeof project_id === "string" ? fars().get(only.get(project_id) ?? "") : undefined;
  }

  /** The moves of this device, and those that take a session from another one. */
  async function listMoves(): Promise<Move[]> {
    const [here, ...there] = await Promise.all([
      local.request("move.list", {}),
      ...[...fars().values()]
        .filter((far) => far.away() === undefined && far.conn.state() === "open")
        // One that goes away meanwhile tells of them once it is back.
        .map((far) => far.conn.request("move.list", {}).then((all) => all.filter((move) => leavesFrom(far, move)), () => [])),
    ]);
    const known = new Set(here.map((move) => move.session_id));
    return [...here, ...there.flat().filter((move) => !known.has(move.session_id))];
  }

  /** What deleting would lose of what is left here of a session that moved; undefined when nothing is left. */
  async function checkHere(sessionId: string): Promise<DeleteCheck | undefined> {
    try {
      return await local.request("session.delete_check", { session_id: sessionId });
    } catch (error) {
      if (error instanceof RpcFailure && error.code === "not_found") return undefined;
      throw error;
    }
  }

  /** Tells of what is still here of a session that `device` has deleted. */
  async function stillHere(title: string, sessionId: string, device: string, error: unknown, withBranch: boolean): Promise<string> {
    const check = await checkHere(sessionId).catch(() => undefined);
    const refused = error instanceof RpcFailure && error.code === "conflict";
    const losing = refused && check !== undefined ? losingIn(check).map((one) => `${nameOf(one.path)}, ${one.what}: ${lostIn(one)} (${one.path})`) : [];
    const commits = refused && withBranch && check !== undefined ? lostWithBranch(check) : "";
    if (commits !== "") losing.push(`Branch ${check!.worktree!.branch}: ${commits}`);
    const again = `To delete that too, delete the session again where the list says “Moved to ${device}”.`;
    if (losing.length === 0)
      return `“${title}” is deleted on ${device}, but what was left of it on this device is still here: ${messageOf(error)}\n${again}`;
    return [
      `“${title}” is deleted on ${device}. What was left of it on this device is still here, as some of that is saved nowhere else:`,
      ...losing,
      again,
    ].join("\n");
  }

  /** Deletes what is left here of a session that `device` has deleted, and answers what of it stays. */
  async function deleteLeftover(sessionId: string, device: string, { deleteBranch = false, ...agreed }: HereLoss): Promise<string | undefined> {
    const session = own.lists.sessions.find((s) => s.id === sessionId);
    if (session === undefined) return undefined;
    try {
      const { branch_stays, folders_stay } = await local.request("session.delete", {
        session_id: sessionId,
        delete_branch: deleteBranch || undefined,
        ...agreed,
      });
      const stays = [branch_stays, folders_stay].filter(Boolean).join("\n");
      return stays === "" ? undefined : `On this device: ${stays}`;
    } catch (error) {
      const told = await stillHere(session.title, sessionId, device, error, deleteBranch);
      // The window takes the row out once this is answered; what is left here gets it back.
      setTimeout(() => {
        const left = view().sessions.get(sessionId);
        if (left !== undefined) speaker.say("session.changed", left.session);
      });
      return told;
    }
  }

  /**
   * Deletes the session where it is, then what is left of it here, which loses no more than `here`
   * agrees to. `checked.on` is the other device the owner was told of, if it was on one.
   */
  async function deleteSession(params: SessionDeleteParams, checked?: { on: string | undefined; here?: HereLoss }): Promise<SessionDeleted> {
    const far = farFor(params);
    // What was agreed to is about one device's copy, and another's must not pay for it.
    if (checked !== undefined && checked.on !== far?.id)
      throw new Error("The device it is on changed since Feresa checked. Delete it again to see what it would lose.");
    if (far === undefined) return local.request("session.delete", params);
    const device = afar(far.id)?.name ?? "the other device";
    const deleted = await askFar(far, "session.delete", params);
    const stays = await deleteLeftover(params.session_id, device, checked?.here ?? {});
    return stays === undefined ? deleted : { ...deleted, folders_stay: [deleted.folders_stay, stays].filter(Boolean).join("\n") };
  }

  async function askFar<M extends keyof Methods>(far: Far, method: M, params: Methods[M]["params"]) {
    try {
      return await far.conn.request(method, params);
    } catch (error) {
      // `unavailable` would have the window wait for this device's own core.
      if (error instanceof RpcFailure && error.code === "unavailable") throw new Error(error.message, { cause: error });
      throw error;
    }
  }

  const conn: Connection = {
    state: local.state,
    on: (event, handler) => (MERGED.has(event) ? speaker.on(event, handler) : local.on(event, handler)),
    async request(method, params) {
      const asked = params as Params;
      if (method === "project.list") {
        await load();
        return [...view().projects.values()] as never;
      }
      if (method === "session.list" && asked.project_id === undefined) {
        await load();
        return [...view().sessions.values()].map(({ session }) => session) as never;
      }
      if (method === "move.list") return (await listMoves()) as never;
      if (method === "session.delete") return (await deleteSession(params as SessionDeleteParams)) as never;
      if (method === "session.reorder") {
        const session_ids = (asked.session_ids as string[]).filter((id) => view().sessions.get(id)?.from === undefined);
        return local.request("session.reorder", { session_ids }) as never;
      }
      if (method === "project.reorder") {
        const project_ids = (asked.project_ids as string[]).filter((id) => !view().only.has(id));
        return local.request("project.reorder", { project_ids }) as never;
      }
      const far = farFor(asked);
      if (far === undefined) return local.request(method, params);
      return askFar(far, method, params);
    },
  };

  return {
    conn,
    /** The other device that has the session; undefined for one that is here. */
    deviceOf: (sessionId: string) => afar(view().sessions.get(sessionId)?.from),
    device: afar,
    /** The device a session moved to that still has something of it here. */
    movedTo(sessionId: string) {
      // What is here changes with the view.
      view();
      const place = own.lists.sessions.find((s) => s.id === sessionId)?.place;
      return place?.type === "moved" ? place.device_id : undefined;
    },
    checkHere,
    /** The branch Feresa made on this device for a session that moved away. */
    branchHere(sessionId: string) {
      const worktree = own.lists.sessions.find((s) => s.id === sessionId)?.worktree;
      return worktree?.made_by_feresa ? worktree.branch : undefined;
    },
    deleteSession,
    /** That device's core alone, with the project ids this window uses. */
    connectionTo: (deviceId: string) => fars().get(deviceId)?.conn,
    /** The project's id on that device, when it is there. */
    projectOn,
    /** The device a project is only on; undefined for one that is here. */
    onlyOn: (projectId: string) => afar(view().only.get(projectId)),
    /** The paired device a session belongs to, also while only what is left of it here can be shown. */
    partOf({ id, place }: Session) {
      const from = view().sessions.get(id)?.from;
      if (from !== undefined || place?.type !== "moved") return from;
      return fars().has(place.device_id) ? place.device_id : undefined;
    },
    /** Whether the owner has folded that device's sessions away. */
    isFolded: (deviceId: string) => folded().has(deviceId),
    fold(deviceId: string, away: boolean) {
      const next = withMember(folded(), deviceId, away);
      writeStored(FOLDED_KEY, JSON.stringify([...next]));
      setFolded(next);
    },
    /** Sessions whose chats have to be read again: they came from another device, or theirs is back. */
    onReread(handler: (sessionIds: string[]) => void) {
      rereads.add(handler);
      return () => void rereads.delete(handler);
    },
  };
}
