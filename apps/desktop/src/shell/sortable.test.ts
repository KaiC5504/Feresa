import { describe, expect, it } from "vitest";
import { firstPosition, reorder } from "../state/order";
import { keepInside, landing, makeRoom, moved, type Slot } from "./sortable";

// Five 38 px rows, 2 px apart, as the sidebar lays them out.
const rows: Slot[] = [0, 1, 2, 3, 4].map((i) => ({ top: i * 40, height: 38 }));

describe("where a held row lands", () => {
  it("takes a neighbour's place once it passes the neighbour's middle", () => {
    expect(landing(rows, 1, 0)).toBe(1);
    expect(landing(rows, 1, 20)).toBe(1);
    expect(landing(rows, 1, 22)).toBe(2);
    expect(landing(rows, 1, 62)).toBe(3);
    expect(landing(rows, 1, -20)).toBe(1);
    expect(landing(rows, 1, -22)).toBe(0);
  });

  it("never lands outside its own list", () => {
    expect(landing(rows, 0, -500)).toBe(0);
    expect(landing(rows, 0, 5000)).toBe(4);
    expect(keepInside(rows, 1, -500)).toBe(-40);
    expect(keepInside(rows, 1, 5000)).toBe(120);
    expect(keepInside(rows, 1, 30)).toBe(30);
  });

  it("works for items of different heights, such as project folders", () => {
    const folders: Slot[] = [
      { top: 0, height: 120 },
      { top: 122, height: 38 },
      { top: 162, height: 80 },
    ];
    // The tall first folder takes the short one's place once its bottom passes that one's middle.
    expect(landing(folders, 0, 20)).toBe(0);
    expect(landing(folders, 0, 22)).toBe(1);
    expect(landing(folders, 2, -42)).toBe(1);
  });
});

describe("making room", () => {
  it("steps the rows between aside by the held row's height and one gap", () => {
    expect(makeRoom(rows, 1, 3)).toEqual([0, 0, -40, -40, 0]);
    expect(makeRoom(rows, 3, 0)).toEqual([40, 40, 40, 0, 0]);
    expect(makeRoom(rows, 2, 2)).toEqual([0, 0, 0, 0, 0]);
  });

  it("moves an item within its list", () => {
    expect(moved(["a", "b", "c", "d"], 0, 2)).toEqual(["b", "c", "a", "d"]);
    expect(moved(["a", "b", "c", "d"], 3, 1)).toEqual(["a", "d", "b", "c"]);
  });
});

describe("the order the core keeps", () => {
  const placed = (...ids: string[]) => ids.map((id, position) => ({ id, position }));
  const order = (items: { id: string; position: number }[]) =>
    [...items].sort((a, b) => a.position - b.position).map((i) => i.id);

  it("hands the given ids the positions they held, in the new order, and leaves the rest be", () => {
    const all = [
      { id: "x", position: -3 },
      { id: "a", position: -2 },
      { id: "b", position: 5 },
      { id: "c", position: 9 },
    ];
    const next = reorder(all, ["c", "a", "b"]);
    expect(order(next)).toEqual(["x", "c", "a", "b"]);
    expect(next.map((i) => i.position)).toEqual([-3, 5, 9, -2]);
    expect(next[0]).toBe(all[0]);
  });

  it("changes only the items that moved", () => {
    const all = placed("d", "c", "b", "a").map((item) => ({ ...item, position: item.position - 3 }));
    const next = reorder(all, ["b", "c"]);
    expect(order(next)).toEqual(["d", "b", "c", "a"]);
    expect(next.filter((item, i) => item !== all[i]).map((i) => [i.id, i.position])).toEqual([
      ["c", -1],
      ["b", -2],
    ]);
  });

  it("reorders a list that is spread among others, such as the pinned", () => {
    const next = reorder(placed("t2", "a2", "t1", "a1"), ["a1", "t1"]);
    expect(order(next)).toEqual(["t2", "a2", "a1", "t1"]);
  });

  it("keeps an item whose place stays, and leaves out ids it does not know", () => {
    const all = placed("a", "b", "c");
    const next = reorder(all, ["a", "gone", "c", "b"]);
    expect(order(next)).toEqual(["a", "c", "b"]);
    expect(next[0]).toBe(all[0]);
  });

  it("gives a new item the place before every other", () => {
    expect(firstPosition([])).toBe(0);
    expect(firstPosition(placed("a", "b"))).toBe(-1);
  });
});
