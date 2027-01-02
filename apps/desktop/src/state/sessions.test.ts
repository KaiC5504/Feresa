import { describe, expect, it } from "vitest";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import { countWorking, firstSession, groupSessions, markHere } from "./sessions";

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

  it("puts a project's active first, then the done, then the idle, each by place", () => {
    const groups = groupSessions(
      [project],
      [
        session("idle", { position: 0 }),
        session("failed-seen", { position: 1, status: "failed" }),
        session("failed", { position: 2, status: "failed", unread: true }),
        session("finished", { position: 3, unread: true }),
        session("needs-you", { position: 4, status: "needs_you", unread: true }),
        session("running", { position: 5, status: "running" }),
      ],
    );
    expect(groups.projects[0]!.sessions.map((s) => s.id)).toEqual([
      "needs-you",
      "running",
      "failed",
      "finished",
      "idle",
      "failed-seen",
    ]);
  });

  it("counts one on its way out as active, and one that has moved away as idle whatever its last turn was", () => {
    const device = { device_id: "d1", device: "Laptop" };
    const groups = groupSessions(
      [project],
      [
        session("moved", { position: 0, status: "running", place: { type: "moved", ...device } }),
        session("here", { position: 1 }),
        session("moving", { position: 2, place: { type: "moving", device: "Laptop" } }),
      ],
    );
    expect(groups.projects[0]!.sessions.map((s) => s.id)).toEqual(["moving", "moved", "here"]);
  });

  it("keeps one that waits for something among the active, whatever its last turn was", () => {
    const waiting = { what: "the checks of #12" };
    const device = { device_id: "d1", device: "Laptop" };
    const sessions = [
      session("idle", { position: 0 }),
      session("finished", { position: 1, unread: true }),
      session("moved", { position: 2, waiting, place: { type: "moved", ...device } }),
      session("failed", { position: 3, status: "failed", waiting }),
      session("rests", { position: 4, waiting }),
      session("asks", { position: 5, status: "needs_you", waiting }),
    ];
    const groups = groupSessions([project], sessions);
    expect(groups.projects[0]!.sessions.map((s) => s.id)).toEqual(["failed", "rests", "asks", "finished", "idle", "moved"]);
    expect(sessions.map(markHere)).toEqual(["idle", "idle", "idle", "waiting", "waiting", "needs_you"]);
  });

  it("does not count one at rest that waits for its checks as at work", () => {
    const waiting = { what: "the checks of #12" };
    expect(countWorking([session("rests", { waiting }), session("runs", { status: "running", waiting: { what: "Build" } })])).toBe(1);
  });

  it("leaves the pinned out of the groups", () => {
    const groups = groupSessions(
      [project],
      [
        session("idle", { pinned: true, pinned_position: 0 }),
        session("running", { pinned: true, pinned_position: 1, status: "running" }),
      ],
    );
    expect(groups.pinned.map((s) => s.id)).toEqual(["idle", "running"]);
  });

  it("puts another device's after the projects here, and leaves out a project only it has", () => {
    const only = { ...project, id: "only-there" };
    const there = new Set(["laptop-idle", "laptop-running", "laptop-other"]);
    const groups = groupSessions(
      [project, only],
      [
        session("here", { position: 9 }),
        session("laptop-idle", { position: 1 }),
        session("laptop-running", { position: 2, status: "running" }),
        session("laptop-other", { position: 0, project_id: only.id }),
      ],
      undefined,
      {
        partOf: ({ id }) => (there.has(id) ? "laptop" : undefined),
        onlyOn: (id) => (id === only.id ? { id: "laptop" } : undefined),
      },
    );
    expect(groups.projects.map((g) => [g.project.id, g.sessions.map((s) => s.id)])).toEqual([[project.id, ["here"]]]);
    expect(groups.devices).toHaveLength(1);
    expect(groups.devices[0]!.sessions.map((s) => s.id)).toEqual(["laptop-running", "laptop-other", "laptop-idle"]);
    expect(firstSession(groups, project.id)?.id).toBe("here");
  });

  it("goes by what the sidebar shows as unread", () => {
    const seen = session("watched", { position: 0, unread: true });
    const groups = groupSessions([project], [seen, session("done", { position: 1, unread: true })], (s) => s.id === "done");
    expect(groups.projects[0]!.sessions.map((s) => s.id)).toEqual(["done", "watched"]);
  });
});
