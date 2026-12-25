export type Size = { width: number; height: number };
export type Place = { x: number; y: number };

const within = (part: number) => Math.min(1, Math.max(0, part));

/** How large the picture is shown in `room`, in CSS pixels; `real` when each of its pixels is one of this screen's. */
export function shownSize(picture: Size, room: Size, real: boolean, density: number): Size {
  const scale = real ? 1 / density : Math.min(room.width / picture.width, room.height / picture.height);
  const whole = (length: number) => Math.round(length * scale * density) / density;
  return { width: whole(picture.width), height: whole(picture.height) };
}

/**
 * Where the picture's left or top edge is. One larger than its room moves against the pointer, `at` from 0 to 1 in the
 * room, so that every part of it can be reached.
 */
export const edgeOf = (shown: number, room: number, at: number) => (shown <= room ? (room - shown) / 2 : (room - shown) * within(at));

/** The place in the picture under a point of the room, from 0 to 1 on both sides; `inside` when it is on the picture. */
export function placeIn(room: Size, shown: Size, x: number, y: number): Place & { inside: boolean } {
  const along = (point: number, length: number, all: number) => (point - edgeOf(length, all, point / all)) / length;
  const [across, down] = [along(x, shown.width, room.width), along(y, shown.height, room.height)];
  return { x: within(across), y: within(down), inside: across >= 0 && across <= 1 && down >= 0 && down <= 1 };
}

/** The other device's pointer as a CSS cursor, as large as the picture shows everything else. */
export function cursorOf(pointer: { png: string | null; x: number; y: number } | undefined, scale: number): string {
  if (pointer === undefined) return "default";
  if (pointer.png === null) return "none";
  const at = [pointer.x, pointer.y].map((length) => Math.round(length * scale)).join(" ");
  return `image-set(url("data:image/png;base64,${pointer.png}") ${(1 / scale).toFixed(4)}x) ${at}, default`;
}
