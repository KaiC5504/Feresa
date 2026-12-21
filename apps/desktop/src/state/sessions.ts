import { createSignal } from "solid-js";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import { byPinnedPosition, byPosition } from "./order";

export type SessionGroups = {
  pinned: Session[];
  projects: { project: Project; sessions: Session[] }[];
};

/** The sidebar's order, as the owner set it: the pinned in their own order first, then each project's; archived left out. */
export function groupSessions(projects: Project[], sessions: Session[]): SessionGroups {
  const known = new Set(projects.map((p) => p.id));
  const shown = sessions.filter((s) => !s.archived && known.has(s.project_id)).sort(byPosition);
  return {
    pinned: shown.filter((s) => s.pinned).sort(byPinnedPosition),
    projects: [...projects].sort(byPosition).map((project) => ({
      project,
      sessions: shown.filter((s) => !s.pinned && s.project_id === project.id),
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
