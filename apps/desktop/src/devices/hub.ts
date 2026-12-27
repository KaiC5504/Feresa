import { type Accessor, batch, createEffect, createMemo, createRoot, createSignal, on, onCleanup } from "solid-js";
import { type Connection, RpcFailure } from "../client/connection";
import type { Device } from "../protocol/Device";
import type { DeviceKind } from "../protocol/DeviceKind";
import type { Move } from "../protocol/Move";
import type { Events, Methods } from "../protocol/methods";
import type { Project } from "../protocol/Project";
import { applyEvent } from "../protocol/reduce";
import type { Session } from "../protocol/Session";
import type { Terminal } from "../protocol/Terminal";
import type { Thread } from "../protocol/Thread";
import type { ThreadSnapshot } from "../protocol/ThreadSnapshot";
import type { ThreadState } from "../protocol/ThreadState";
import { holdSends, messageOf } from "../state/app";
import { createJournal, mergeReply } from "../state/journal";
import { byPosition } from "../state/order";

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

/**
 * One connection for the whole window: this device's core, with the sessions of its paired devices
 * among its own. What names a session, chat, terminal or project goes to the device that has it.
 */
export type Hub = {
  conn: Connection;
  /** The other device that has the session; undefined for one that is here. */
  deviceOf(sessionId: string): Afar | undefined;
  device(deviceId: string): Afar | undefined;
  /** The device a session moved to that still has something of it here. */
  movedTo(sessionId: string): string | undefined;
  /** That device's core alone, with the project ids this window uses. */
  connectionTo(deviceId: string): Connection | undefined;
  /** The project's id on that device, when it is there. */
  projectOn(deviceId: string, projectId: string): string | undefined;
  /** The device a project is only on; undefined for one that is here. */
  onlyOn(projectId: string): Afar | undefined;
  /** Sessions whose chats have to be read again: they came from another device, or theirs is back. */
  onReread(handler: (sessionIds: string[]) => void): () => void;
};

const KEPT_KEY = "feresa.afar.";
const FOLDED_KEY = "feresa.afarFolded";
const KEEP_AFTER_MS = 1_000;
/** A connection that drops and comes back sooner than this greys nothing. */
const AWAY_AFTER_MS = 3_000;
/** How many chats of a device stay readable while it is away. */
const CHATS_KEPT = 20;

type Kept = { projects: Project[]; sessions: Session[] };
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
];

function read<T>(key: string): T | undefined {
  try {
    return (JSON.parse(localStorage.getItem(key) ?? "null") as T | null) ?? undefined;
  } catch {
    return undefined;
  }
}

function write(key: string, value: unknown) {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // A full or blocked storage only shows less while the device is off.
  }
}

const repoOf = ({ github }: Project) => github && `${github.owner}/${github.repo}`.toLowerCase();

/** The project among `all` that is the same one on another device. */
function sameProject(all: Project[], project: Project): Project | undefined {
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
      const set = handlers.get(event) ?? new Set();
      handlers.set(event, set);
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
  const put = <T extends { id: string }>(list: T[], item: T) =>
    list.some((it) => it.id === item.id) ? list.map((it) => (it.id === item.id ? item : it)) : [...list, item];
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
    /** Follows the connection's changes, telling after each. */
    follow(conn: Connection, changed: () => void): () => void {
      const offs = [
        conn.on("project.changed", (project) => {
          journal.touch(project.id);
          lists.projects = put(lists.projects, project);
          changed();
        }),
        conn.on("project.removed", ({ project_id }) => {
          journal.touch(project_id);
          lists.projects = lists.projects.filter((p) => p.id !== project_id);
          // The core sends no events for a removed project's sessions.
          for (const session of lists.sessions) if (session.project_id === project_id) journal.touch(session.id);
          lists.sessions = lists.sessions.filter((s) => s.project_id !== project_id);
          changed();
        }),
        conn.on("session.changed", (session) => {
          journal.touch(session.id);
          lists.sessions = put(lists.sessions, session);
          changed();
        }),
        conn.on("session.removed", ({ session_id }) => {
          journal.touch(session_id);
          lists.sessions = lists.sessions.filter((s) => s.id !== session_id);
          changed();
        }),
      ];
      return () => offs.forEach((off) => off());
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
    const { lists, load, follow } = createLists(read<Kept>(KEPT_KEY + id));
    const speaker = createSpeaker();
    /** The session of each chat and terminal it has told of. */
    const threads = new Map<string, string>();
    const terminals = new Map<string, string>();
    const chatLists = new Map<string, Thread[]>();
    const terminalLists = new Map<string, Terminal[]>();
    const chats = new Map<string, { snapshot: ThreadSnapshot; state: ThreadState }>();

    // Another build may take the connection that this one refused.
    const reached = createMemo(() => (device().online ? `on ${device().built_ms ?? ""}` : undefined));
    createEffect(
      on(reached, (on) => {
        if (on === undefined) return;
        const link = dial(id);
        const off = subscribe(link);
        setDialed(() => link);
        onCleanup(() => {
          off();
          setDialed();
          link.close();
        });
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
      if (!online) return `${name} is off`;
      if (dialed()?.refused()) return `Update Feresa on ${name}`;
      return silent() ? `${name} does not answer` : undefined;
    });
    createEffect(on(away, () => told.changed(), { defer: true }));

    function mapped<T>(value: T, idOf: IdOf): T {
      if (Array.isArray(value)) return value.map((item) => mapped(item, idOf)) as T;
      if (typeof value !== "object" || value === null || !("project_id" in value)) return value;
      return typeof value.project_id === "string" ? { ...value, project_id: idOf(id, value.project_id) } : value;
    }

    let keeping: ReturnType<typeof setTimeout> | undefined;
    onCleanup(() => clearTimeout(keeping));
    function changed() {
      clearTimeout(keeping);
      keeping = setTimeout(() => {
        const sessions = lists.sessions.filter((s) => !s.archived);
        write(KEPT_KEY + id, { projects: lists.projects, sessions });
      }, KEEP_AFTER_MS);
      told.changed();
    }

    function noteEvent<E extends keyof Events>(event: E, data: Events[E]) {
      if (event === "thread.changed") {
        const thread = data as Thread;
        threads.set(thread.id, thread.session_id);
      } else if (event === "thread.alert") {
        const { thread_id, session_id } = data as Events["thread.alert"];
        threads.set(thread_id, session_id);
      } else if (event === "terminal.changed") {
        const terminal = data as Terminal;
        terminals.set(terminal.id, terminal.session_id);
      } else if (event === "thread.event") {
        const { thread_id, seq, event: change } = data as Events["thread.event"];
        const chat = chats.get(thread_id);
        if (chat === undefined || seq <= chat.state.seq) return;
        // Copied, as the chat on screen adds to the same objects.
        if (applyEvent(chat.state, seq, structuredClone(change)) !== "ok") chats.delete(thread_id);
      }
    }

    function subscribe(link: Dialed): () => void {
      const offs = [
        follow(link, changed),
        ...PASSED.map((event) =>
          link.on(event, (data) => {
            noteEvent(event, data);
            speaker.say(event, mapped(data, told.shownId));
          }),
        ),
        createRoot((stop) => {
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
          return stop;
        }),
      ];
      return () => offs.forEach((off) => off());
    }

    function noteReply(method: keyof Methods, params: Params, reply: unknown) {
      if (method === "thread.list") {
        chatLists.set(params.session_id as string, reply as Thread[]);
        for (const thread of reply as Thread[]) threads.set(thread.id, thread.session_id);
      } else if (method === "terminal.list") {
        terminalLists.set(params.session_id as string, reply as Terminal[]);
        for (const terminal of reply as Terminal[]) terminals.set(terminal.id, terminal.session_id);
      } else if (method === "thread.create" || method === "thread.fork") {
        const thread = reply as Thread;
        threads.set(thread.id, thread.session_id);
      } else if (method === "terminal.create") {
        const terminal = reply as Terminal;
        terminals.set(terminal.id, terminal.session_id);
      } else if (method === "thread.open") {
        const snapshot = structuredClone(reply as ThreadSnapshot);
        const { seq, items, meta, thread } = snapshot;
        chats.delete(thread.id);
        chats.set(thread.id, { snapshot, state: { seq, items, meta, status: thread.status } });
        for (const oldest of [...chats.keys()].slice(0, -CHATS_KEPT)) chats.delete(oldest);
      }
    }

    function lastKnown(method: keyof Methods, params: Params): unknown {
      if (method === "thread.list") return chatLists.get(params.session_id as string);
      if (method === "terminal.list") return terminalLists.get(params.session_id as string);
      const chat = method === "thread.open" ? chats.get(params.thread_id as string) : undefined;
      if (chat === undefined) return undefined;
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
      sessionOfThread: (threadId: string) => threads.get(threadId),
      sessionOfTerminal: (terminalId: string) => terminals.get(terminalId),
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

/** Each device counts places on its own, so among the sessions here another one goes by its age. */
function positionAmong(here: Session[], session: Session): number {
  if (here.length === 0) return session.position;
  const older = here.find((s) => s.created_ms <= session.created_ms);
  const before = 0.3 + session.created_ms / 1e13;
  return (older === undefined ? here.at(-1)!.position + 1 : older.position) - before;
}

/** Without `dial` the window knows only its own core. Call inside a reactive root. */
export function createHub(local: Connection, dial?: Dial): Hub {
  if (dial === undefined)
    return {
      conn: local,
      deviceOf: () => undefined,
      device: () => undefined,
      movedTo: () => undefined,
      connectionTo: () => undefined,
      projectOn: () => undefined,
      onlyOn: () => undefined,
      onReread: () => () => {},
    };

  const own = createLists();
  const [fars, setFars] = createSignal<ReadonlyMap<string, Far>>(new Map());
  const [view, setView] = createSignal(emptyView());
  const speaker = createSpeaker();
  const rereads = new Set<(sessionIds: string[]) => void>();
  let folded = new Set(read<string[]>(FOLDED_KEY));
  let ready = false;

  function look(): View {
    const before = view();
    const next = emptyView();
    const shown = [...own.lists.projects];
    let last = Math.max(0, ...shown.map((p) => p.position));
    for (const far of fars().values()) {
      const ids = new Map<string, string>();
      next.ids.set(far.id, ids);
      for (const project of [...far.lists.projects].sort(byPosition)) {
        const known = sameProject(shown, project);
        ids.set(project.id, known?.id ?? project.id);
        if (known !== undefined) continue;
        const added = { ...project, position: ++last, collapsed: folded.has(project.id) };
        const was = before.projects.get(project.id);
        shown.push(was !== undefined && same(was, added) ? was : added);
        next.only.set(project.id, far.id);
      }
    }
    for (const project of shown) next.projects.set(project.id, project);

    const inProject = new Map<string, Session[]>();
    for (const session of [...own.lists.sessions].sort(byPosition)) {
      next.sessions.set(session.id, { session, from: undefined, source: session });
      inProject.set(session.project_id, [...(inProject.get(session.project_id) ?? []), session]);
    }
    for (const far of fars().values()) {
      for (const source of far.lists.sessions) {
        if (source.place?.type === "moved" || source.place?.type === "arriving") continue;
        const other = next.sessions.get(source.id);
        // What is left of it here says where it went, and offers to use it here again.
        if (other !== undefined && other.from === undefined && (other.session.place?.type !== "moved" || far.away() !== undefined))
          continue;
        if (other?.from !== undefined && fars().get(other.from)?.away() === undefined) continue;
        const project_id = next.ids.get(far.id)?.get(source.project_id) ?? source.project_id;
        const position = positionAmong(inProject.get(project_id) ?? [], source);
        const session = { ...source, project_id, position };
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
    const far = createFar(device, dial!, {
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
      localStorage.removeItem(KEPT_KEY + id);
    }
    if (known.size === fars().size && [...known.keys()].every((id) => fars().has(id))) return;
    setFars(known);
    recompute();
  }

  onCleanup(own.follow(local, recompute));
  for (const event of OF_SESSIONS)
    onCleanup(
      local.on(event, (data) => {
        if (view().sessions.get(data.session_id)?.from === undefined) speaker.say(event, data);
      }),
    );
  for (const event of AS_TOLD) onCleanup(local.on(event, (data) => speaker.say(event, data)));
  onCleanup(local.on("move.changed", (move) => speaker.say("move.changed", move)));
  let heard = 0;
  onCleanup(
    local.on("devices.changed", ({ devices }) => {
      heard += 1;
      keepDevices(devices);
    }),
  );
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
    // The chats of a session that moved are known on both sides.
    const having = (sessionOf: (far: Far) => string | undefined) =>
      [...fars().values()].find((far) => sessions.get(sessionOf(far) ?? "")?.from === far.id);
    if (typeof session_id === "string") return fars().get(sessions.get(session_id)?.from ?? "");
    if (typeof thread_id === "string") return having((far) => far.sessionOfThread(thread_id));
    if (typeof terminal_id === "string") return having((far) => far.sessionOfTerminal(terminal_id));
    return typeof project_id === "string" ? fars().get(only.get(project_id) ?? "") : undefined;
  }

  /** Folding is this window's own business: the other device's window folds as its owner left it. */
  function fold(projectId: string, collapsed: boolean): Project {
    folded = new Set([...folded].filter((id) => id !== projectId));
    if (collapsed) folded.add(projectId);
    write(FOLDED_KEY, [...folded]);
    recompute();
    return view().projects.get(projectId)!;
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

  /** Deletes what is left here of a session that moved, and answers why some of it stays. */
  async function deleteLeftover(sessionId: string): Promise<string | undefined> {
    if (!own.lists.sessions.some((s) => s.id === sessionId)) return undefined;
    try {
      await local.request("session.delete", { session_id: sessionId });
      return undefined;
    } catch (error) {
      // The window takes the row out once this is answered; what is left here gets it back.
      setTimeout(() => {
        const left = view().sessions.get(sessionId);
        if (left !== undefined) speaker.say("session.changed", left.session);
      });
      return `What is left of it on this device stays: ${messageOf(error)}`;
    }
  }

  async function askFar<M extends keyof Methods>(far: Far, method: M, params: Methods[M]["params"]) {
    try {
      const reply = await far.conn.request(method, params);
      if (method !== "session.delete") return reply;
      const deleted = reply as Methods["session.delete"]["result"];
      const stays = await deleteLeftover((params as Params).session_id as string);
      if (stays === undefined) return reply;
      return { ...deleted, folders_stay: [deleted.folders_stay, stays].filter(Boolean).join("\n") } as never;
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
      if (method === "project.update" && typeof asked.collapsed === "boolean")
        return fold(asked.project_id as string, asked.collapsed) as never;
      return askFar(far, method, params);
    },
  };

  return {
    conn,
    deviceOf: (sessionId) => afar(view().sessions.get(sessionId)?.from),
    device: afar,
    movedTo(sessionId) {
      // What is here changes with the view.
      view();
      const place = own.lists.sessions.find((s) => s.id === sessionId)?.place;
      return place?.type === "moved" ? place.device_id : undefined;
    },
    connectionTo: (deviceId) => fars().get(deviceId)?.conn,
    projectOn,
    onlyOn: (projectId) => afar(view().only.get(projectId)),
    onReread(handler) {
      rereads.add(handler);
      return () => rereads.delete(handler);
    },
  };
}
