const SPS = 7;
const isSlice = (type: number) => type === 1 || type === 5;

export const isSameData = (a: Uint8Array | undefined, b: Uint8Array) => a?.length === b.length && a.every((byte, i) => byte === b[i]);

/** The stream's description of itself, which comes before a key frame's picture. */
export function spsIn(data: Uint8Array): Uint8Array | undefined {
  const startsAt = (i: number) => data[i] === 0 && data[i + 1] === 0 && data[i + 2] === 1;
  for (let i = 0; i + 3 < data.length; i++) {
    if (!startsAt(i)) continue;
    const type = data[i + 3]! & 31;
    if (isSlice(type)) return undefined;
    if (type !== SPS) continue;
    let end = i + 4;
    while (end < data.length && !startsAt(end) && !(data[end] === 0 && startsAt(end + 1))) end++;
    return data.slice(i + 3, end);
  }
  return undefined;
}

/** Its profile, constraints and level, as a decoder is told of them. A simulator's record has them at the same place. */
export const codecOf = (sps: Uint8Array) =>
  `avc1.${[...sps.subarray(1, 4)].map((byte) => byte.toString(16).padStart(2, "0")).join("")}`;
