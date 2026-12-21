import { describe, expect, it } from "vitest";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import { groupSessions } from "./sessions";

const project: Project = {
  id: "p1",
  name: "app",
  path: "D:/Repos/Apps/app",
  is_git: true,
  position: 0,
  collapsed: false,
  created_ms: 0,
};

function session(id: string, extra: Partial<Session>): Session {
  return {
    id,
    project_id: "p1",
    title: id,
    workdir: project.path,
    pinned: false,
    archived: false,
    unread: false,
    status: "idle",
    position: 0,
    created_ms: 0,
    updated_ms: 0,
    ...extra,
  };
}

describe("grouping the sidebar", () => {
  it("puts the pinned in the Pinned list's own order", () => {
    const groups = groupSessions(
      [project],
      [
        session("first-in-project", { position: 0, pinned: true, pinned_position: 5 }),
        session("unpinned", { position: 1 }),
        session("first-pinned", { position: 2, pinned: true, pinned_position: -3 }),
      ],
    );
    expect(groups.pinned.map((s) => s.id)).toEqual(["first-pinned", "first-in-project"]);
    expect(groups.projects[0]!.sessions.map((s) => s.id)).toEqual(["unpinned"]);
  });
});
