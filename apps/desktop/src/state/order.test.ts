import { describe, expect, it } from "vitest";
import { createFakeConnection } from "../client/fake";
import { byPinnedPosition, reorder } from "./order";

type Row = { id: string; position: number; pinned: boolean; pinned_position?: number };

describe("the Pinned list's own order", () => {
  const rows: Row[] = [
    { id: "a", position: 0, pinned: true, pinned_position: -2 },
    { id: "b", position: 1, pinned: false },
    { id: "c", position: 2, pinned: true, pinned_position: -1 },
    { id: "d", position: 3, pinned: true, pinned_position: 4 },
  ];

  it("orders the pinned by their place in Pinned", () => {
    const pinned: Row[] = [
      { id: "x", position: 0, pinned: true, pinned_position: 3 },
      { id: "y", position: 1, pinned: true, pinned_position: -1 },
      { id: "z", position: 2, pinned: true, pinned_position: 3 },
    ];
    expect([...pinned].sort(byPinnedPosition).map((r) => r.id)).toEqual(["y", "x", "z"]);
  });

  it("reorders the pinned among themselves without moving them in their projects", () => {
    const next = reorder(rows, ["d", "a"]);
    expect(next.map((r) => [r.id, r.position, r.pinned_position])).toEqual([
      ["a", 0, 4],
      ["b", 1, undefined],
      ["c", 2, -1],
      ["d", 3, -2],
    ]);
    expect(next[1]).toBe(rows[1]);
    expect(next[2]).toBe(rows[2]);
  });

  it("orders unpinned sessions by their place in the project as before", () => {
    const next = reorder(rows, ["b"]);
    expect(next).toEqual(rows);
  });
});

describe("the fake core's Pinned list", () => {
  it("pins a session first in Pinned, reorders the pinned apart and refuses a mixed reorder", async () => {
    const conn = createFakeConnection({ projects: [], sessions: [], threads: [], snapshots: {} });
    const project = await conn.request("project.add", { path: "D:/Repos/Apps/app" });
    const make = (title: string) => conn.request("session.create", { project_id: project.id, title, worktree: false });
    const [a, b, c] = [await make("a"), await make("b"), await make("c")];
    await conn.request("session.update", { session_id: b.id, pinned: true });
    await conn.request("session.update", { session_id: a.id, pinned: true });
    const listed = () => conn.request("session.list", {});
    const pinnedOrder = async () =>
      (await listed())
        .filter((s) => s.pinned)
        .sort(byPinnedPosition)
        .map((s) => s.title);
    expect(await pinnedOrder()).toEqual(["a", "b"]);
    const before = (await listed()).map((s) => [s.title, s.position]);

    await conn.request("session.reorder", { session_ids: [b.id, a.id] });
    expect(await pinnedOrder()).toEqual(["b", "a"]);
    expect((await listed()).map((s) => [s.title, s.position])).toEqual(before);

    await expect(conn.request("session.reorder", { session_ids: [a.id, c.id] })).rejects.toMatchObject({
      code: "bad_request",
    });
    const unpinned = await conn.request("session.update", { session_id: a.id, pinned: false });
    expect(unpinned.pinned_position).toBeUndefined();
  });
});
