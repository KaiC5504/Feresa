import type { Move } from "../protocol/Move";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import type { SessionStatus } from "../protocol/SessionStatus";
import type { Waiting } from "../protocol/Waiting";
import type { MarkStatus } from "../ui/StatusMark";
import { createList } from "./collections";
import { byGroup, byPinnedPosition, byPosition, firstPosition, groupOf } from "./order";

export type SessionGroups = {
  pinned: Session[];
  projects: { project: Project; sessions: Session[] }[];
  /** What runs on each of the owner's other devices. */
  devices: { id: string; sessions: Session[] }[];
};

/** Which sessions and projects are not on this device. */
export type Elsewhere = {
  /** The device whose part of the sidebar a session stands in; undefined for one among the projects here. */
  partOf(session: Session): string | undefined;
  /** The device a project is only on; undefined for one that is here. */
  onlyOn(projectId: string): { id: string } | undefined;
};

export const NOWHERE: Elsewhere = { partOf: () => undefined, onlyOn: () => undefined };

/**
 * The sidebar's order: the pinned first, as the owner set them, then each project's that are here, then
 * each other device's, both by group and by place within it; archived left out. `isUnread` is what the
 * sidebar shows, when that is not the core's word. The chats without a project are left out while there are none.
 */
export function groupSessions(
  projects: Project[],
  sessions: Session[],
  isUnread: (session: Session) => boolean = (session) => session.unread,
  elsewhere: Elsewhere = NOWHERE,
): SessionGroups {
  const known = new Set(projects.map((p) => p.id));
  const shown = sessions.filter((s) => !s.archived && known.has(s.project_id)).sort(byPosition);
  const group = new Map(shown.map((s) => [s.id, groupOf(markHere(s), isUnread(s))]));
  const grouped = shown.filter((s) => !s.pinned).sort((a, b) => byGroup(group.get(a.id)!, group.get(b.id)!));
  const here: Session[] = [];
  const devices = new Map<string, Session[]>();
  for (const session of grouped) {
    const device = elsewhere.partOf(session);
    if (device === undefined) here.push(session);
    else devices.set(device, [...(devices.get(device) ?? []), session]);
  }
  return {
    pinned: shown.filter((s) => s.pinned).sort(byPinnedPosition),
    projects: projects
      .filter((project) => elsewhere.onlyOn(project.id) === undefined)
      .sort(byPosition)
      .map((project) => ({ project, sessions: here.filter((s) => s.project_id === project.id) }))
      .filter(({ project, sessions }) => project.chats !== true || sessions.length > 0),
    devices: [...devices].map(([id, sessions]) => ({ id, sessions })),
  };
}

/**
 * What the session is doing on this device. One that is not here can keep the status of a turn its move
 * cut off, though nothing works on that turn here; a move under way is work of its own.
 */
export function statusHere(session: Session): SessionStatus {
  if (session.place?.type === "moving") return "running";
  return session.place === undefined ? session.status : "idle";
}

/** What the session waits for on this device while its agents rest; nothing once it needs the owner. */
export function waitsHere({ place, status, waiting }: Session): Waiting | undefined {
  return place === undefined && status !== "needs_you" ? waiting : undefined;
}

/** The status its mark shows. */
export const markHere = (session: Session): MarkStatus =>
  waitsHere(session) === undefined ? statusHere(session) : "waiting";

/** A move under way as the window tells it. */
export type Going = {
  sessionId: string;
  title: string;
  /** The other device. */
  device: string;
  arriving: boolean;
  /** Past the point where stopping Feresa would undo it. */
  handing: boolean;
};

/**
 * Every move under way: those listed, and those only a session's place tells of while the list has not
 * come. The core says "moved" from the hand-over on, so an unlisted one that is moving is still before it.
 */
export function movesUnderWay(moves: Move[], sessions: Session[]): Going[] {
  const listed = moves.map(({ session_id, device, arriving, phase }) => ({
    sessionId: session_id,
    title: arriving?.title ?? sessions.find((s) => s.id === session_id)?.title ?? "the session",
    device,
    arriving: arriving !== undefined,
    handing: phase.type === "handing_over",
  }));
  const unlisted = sessions.flatMap(({ id, title, place }) =>
    place?.type !== "moving" || moves.some((m) => m.session_id === id)
      ? []
      : [{ sessionId: id, title, device: place.device, arriving: false, handing: false }],
  );
  return [...listed, ...unlisted];
}

const worksHere = ({ place, status }: Session) => place === undefined && (status === "running" || status === "needs_you");

/** How many sessions have an agent at work here, or waiting on the owner; those on the move are not among them. */
export const countWorking = (sessions: Session[]) => sessions.filter(worksHere).length;

/** How many sessions besides `sessionId` still need this device: at work on it, or on the move. */
export function countStillHere(sessions: Session[], going: Going[], sessionId: string): number {
  const ids = new Set([...sessions.filter(worksHere).map((s) => s.id), ...going.map((g) => g.sessionId)]);
  ids.delete(sessionId);
  return ids.size;
}

/** The session the sidebar shows first for a project, or overall; one still arriving is never picked for the owner. */
export function firstSession(groups: SessionGroups, projectId?: string): Session | undefined {
  const lists = [groups.pinned, ...groups.projects.map((g) => g.sessions), ...groups.devices.map((g) => g.sessions)];
  return lists.flat().find((s) => !isArriving(s) && (projectId === undefined || s.project_id === projectId));
}

export const isArriving = (session: Session | undefined) => session?.place?.type === "arriving";

const COMING = "coming:";

/** Whether the project is only the name an arriving session came with. */
export const isComingProject = (projectId: string) => projectId.startsWith(COMING);

/**
 * Rows for the sessions on their way here that the core has no row for yet, each in its project, or
 * under that project's name while the project itself is still being sent.
 */
export function comingRows(
  moves: Move[],
  projects: Project[],
  sessions: Session[],
): { projects: Project[]; sessions: Session[] } {
  const rows: Session[] = [];
  const named = new Map<string, Project>();
  for (const { session_id, device_id, device, arriving, updated_ms } of moves) {
    if (arriving === undefined || sessions.some((s) => s.id === session_id)) continue;
    const known = projects.some((p) => p.id === arriving.project_id);
    const project_id = known ? arriving.project_id! : COMING + arriving.project;
    if (!known)
      named.set(project_id, {
        id: project_id,
        name: arriving.project,
        path: "",
        is_git: false,
        position: Math.max(0, ...projects.map((p) => p.position)) + 1,
        collapsed: false,
        created_ms: updated_ms,
      });
    rows.push({
      id: session_id,
      project_id,
      title: arriving.title,
      workdir: "",
      pinned: false,
      archived: false,
      status: "idle",
      unread: false,
      position: firstPosition(sessions),
      created_ms: updated_ms,
      updated_ms,
      place: { type: "arriving", device_id, device },
    });
  }
  return { projects: [...named.values()], sessions: rows };
}

export function createSessions() {
  const sessions = createList<Session>();
  return {
    ...sessions,
    /** Drops the project's sessions and returns their ids. */
    dropProject(projectId: string): string[] {
      const gone = sessions.list().filter((s) => s.project_id === projectId);
      sessions.set((all) => all.filter((s) => s.project_id !== projectId));
      return gone.map((s) => s.id);
    },
  };
}
