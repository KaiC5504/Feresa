import type { MarkStatus } from "../ui/StatusMark";

type Placed = { id: string; position: number };
type Pinnable = Placed & { pinned?: boolean; pinned_position?: number };

function byId(a: Placed, b: Placed): number {
  return a.id < b.id ? -1 : a.id > b.id ? 1 : 0;
}

/** The sidebar's order: by position, then by id, as the core lists them. */
export function byPosition(a: Placed, b: Placed): number {
  return a.position - b.position || byId(a, b);
}

/** The groups a project's list shows its sessions in, first to last; the core lifts by the same ones. */
const GROUPS = ["active", "done", "idle"] as const;
export type SessionGroup = (typeof GROUPS)[number];

/** Active while a turn is under way or something is waited for, the owner included; done once it ends, until it is seen. */
export function groupOf(status: MarkStatus, unread: boolean): SessionGroup {
  if (status === "running" || status === "waiting" || status === "needs_you") return "active";
  return unread ? "done" : "idle";
}

export function byGroup(a: SessionGroup, b: SessionGroup): number {
  return GROUPS.indexOf(a) - GROUPS.indexOf(b);
}

/** Where a pinned session sits in the Pinned list; its project place when the core sent none. */
function pinnedAt(item: Pinnable): number {
  return item.pinned_position ?? item.position;
}

/** The Pinned list's own order: by place in Pinned, then by id. */
export function byPinnedPosition(a: Pinnable, b: Pinnable): number {
  return pinnedAt(a) - pinnedAt(b) || byId(a, b);
}

/**
 * The core's reorder: `ids` take that order in the places they hold among `all`, the positions
 * they hold going to them lowest first, and every other item keeps its own. Sessions that are all
 * pinned are ordered in the Pinned list, which leaves their places in their projects alone. Ids not
 * in `all` are left out. Items whose position stays are returned as they were.
 */
export function reorder<T extends Pinnable>(all: readonly T[], ids: readonly string[]): T[] {
  const known = new Map(all.map((item) => [item.id, item]));
  const moving = ids.filter((id) => known.has(id));
  const pinned = moving.length > 0 && moving.every((id) => known.get(id)!.pinned === true);
  const at = pinned ? pinnedAt : (item: T) => item.position;
  const positions = moving.map((id) => at(known.get(id)!)).sort((a, b) => a - b);
  const placed = new Map(moving.map((id, index) => [id, positions[index]]));
  return all.map((item) => {
    const position = placed.get(item.id);
    if (position === undefined || position === at(item)) return item;
    return pinned ? { ...item, pinned_position: position } : { ...item, position };
  });
}

/** The position that puts a new item before every other, as the core gives it. */
export function firstPosition(all: readonly Placed[]): number {
  return all.length === 0 ? 0 : Math.min(...all.map((item) => item.position)) - 1;
}
