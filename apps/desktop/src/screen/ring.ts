const MS = 48;
const ROOM = 250 * MS;
/** So much is waited for before it plays, against sound that comes unevenly. */
const BEGINS_WITH = 30 * MS;
const MOST = 90 * MS;
const CUT_TO = 40 * MS;

/** 48 kHz stereo sound on its way to the speakers. It drops the oldest rather than fall behind the picture. */
export function createRing() {
  const samples = new Float32Array(ROOM * 2);
  let from = 0;
  let held = 0;
  let plays = false;

  return {
    held: () => held / MS,
    push(now: Int16Array) {
      const all = now.length >> 1;
      const count = Math.min(all, ROOM);
      const over = Math.max(0, held + count - ROOM);
      from = (from + over) % ROOM;
      held -= over;
      for (let i = 0; i < count; i++) {
        const to = ((from + held + i) % ROOM) * 2;
        const at = (all - count + i) * 2;
        samples[to] = now[at]! / 32768;
        samples[to + 1] = now[at + 1]! / 32768;
      }
      held += count;
      if (held <= MOST) return;
      from = (from + held - CUT_TO) % ROOM;
      held = CUT_TO;
    },
    /** Fills both, with silence where there is no sound. */
    pull(left: Float32Array, right: Float32Array) {
      plays ||= held >= BEGINS_WITH;
      const count = plays ? Math.min(held, left.length) : 0;
      for (let i = 0; i < count; i++) {
        const at = ((from + i) % ROOM) * 2;
        left[i] = samples[at]!;
        right[i] = samples[at + 1]!;
      }
      left.fill(0, count);
      right.fill(0, count);
      from = (from + count) % ROOM;
      held -= count;
      if (count < left.length) plays = false;
    },
    clear() {
      held = 0;
      plays = false;
    },
  };
}
