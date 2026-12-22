import { createSignal } from "solid-js";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import { byGroup, byPinnedPosition, byPosition, groupOf } from "./order";

export type SessionGroups = {
  pinned: Session[];
  projects: { project: Project; sessions: Session[] }[];
};

/**
 * The sidebar's order: the pinned first, as the owner set them, then each project's by group and by
 * place within it; archived left out. `isUnread` is what the sidebar shows, when that is not the core's word.
 */
export function groupSessions(
  projects: Project[],
  sessions: Session[],
  isUnread: (session: Session) => boolean = (session) => session.unread,
): SessionGroups {
  const known = new Set(projects.map((p) => p.id));
  const shown = sessions.filter((s) => !s.archived && known.has(s.project_id)).sort(byPosition);
  const group = new Map(shown.map((s) => [s.id, groupOf(s.status, isUnread(s))]));
  const grouped = shown.filter((s) => !s.pinned).sort((a, b) => byGroup(group.get(a.id)!, group.get(b.id)!));
  return {
    pinned: shown.filter((s) => s.pinned).sort(byPinnedPosition),
    projects: [...projects].sort(byPosition).map((project) => ({
      project,
      sessions: grouped.filter((s) => s.project_id === project.id),
    })),
  };
}

/** The session the sidebar shows first for a project, or overall. */
export function firstSession(groups: SessionGroups, projectId?: string): Session | undefined {
  if (projectId === undefined) return groups.pinned[0] ?? groups.projects.find((g) => g.sessions.length)?.sessions[0];
  return (
    groups.pinned.find((s) => s.project_id === projectId) ??
    groups.projects.find((g) => g.project.id === projectId)?.sessions[0]
  );
}

export function createSessions() {
  const [list, set] = createSignal<Session[]>([]);
  return {
    list,
    set,
    upsert(session: Session) {
      set((all) =>
        all.some((s) => s.id === session.id) ? all.map((s) => (s.id === session.id ? session : s)) : [...all, session],
      );
    },
    drop(sessionId: string) {
      set((all) => all.filter((s) => s.id !== sessionId));
    },
    /** Drops the project's sessions and returns their ids. */
    dropProject(projectId: string): string[] {
      const gone = list()
        .filter((s) => s.project_id === projectId)
        .map((s) => s.id);
      set((all) => all.filter((s) => s.project_id !== projectId));
      return gone;
    },
  };
}
