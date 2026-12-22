import type { PhoneCode } from "../protocol/PhoneCode";
import { seeded } from "../styles/stars";

/** As big as a real code with the PC's key, a relay and the secret in it. */
const SIZE = 53;
const EYE = ["1111111", "1000001", "1011101", "1011101", "1011101", "1000001", "1111111"];

/** Looks like a QR code and says nothing; another for each `seed`. */
export function fakeCode(seed: number, expires_ms: number): PhoneCode {
  const next = seeded(seed * 7919 + 1);
  const eyes = [
    [0, 0],
    [SIZE - 7, 0],
    [0, SIZE - 7],
  ] as const;
  let modules = "";
  for (let y = 0; y < SIZE; y++)
    for (let x = 0; x < SIZE; x++) {
      const eye = eyes.find(([left, top]) => x >= left - 1 && x <= left + 7 && y >= top - 1 && y <= top + 7);
      modules += eye === undefined ? (next() > 0.5 ? "1" : "0") : (EYE[y - eye[1]]?.[x - eye[0]] ?? "0");
    }
  return { size: SIZE, modules, expires_ms };
}
