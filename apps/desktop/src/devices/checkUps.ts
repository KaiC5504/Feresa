import { createEffect, createSignal, on } from "solid-js";
import { count } from "../flows/losses";
import type { CheckedDevice } from "../protocol/CheckedDevice";
import type { CheckUp } from "../protocol/CheckUp";
import type { Devices } from "../protocol/Devices";
import { messageOf } from "../state/app";
import type { DevicesState } from "../state/devices";
import { dayAndTime } from "./words";

export interface Checked {
  /** A check is under way. */
  busy: boolean;
  /** Whether the last one got there; undefined before it ended. */
  reached?: boolean;
  last?: CheckUp;
  /** Why it could not be asked for. */
  problem?: string;
}

const keyOf = (of: CheckedDevice) => (of.type === "paired" ? of.device_id : of.type);
const paired = (device_id: string): CheckedDevice => ({ type: "paired", device_id });

export const problems = (last?: CheckUp) => last?.lines.filter((line) => line.state === "problem") ?? [];
export const unknowns = (last?: CheckUp) => last?.lines.filter((line) => line.state === "unknown") ?? [];

/** What a device's check comes to, for its tile; undefined while nothing is known. */
export function checkWord(checked: Checked | undefined, isOn: boolean, now = Date.now()): { text: string; warn?: boolean } | undefined {
  if (checked === undefined) return undefined;
  const { busy, last, problem } = checked;
  if (busy) return { text: "Checking" };
  if (!isOn) return last && { text: `Off · checked ${dayAndTime(last.checked_ms, now)}` };
  if (problem !== undefined) return { text: "Could not be checked" };
  if (last === undefined) return undefined;
  const wrong = problems(last).length;
  if (wrong > 0) return { text: `${count(wrong, "thing")} to fix`, warn: true };
  const open = unknowns(last).length;
  return { text: open > 0 ? `${count(open, "thing")} not known` : "Ready" };
}

/** Checks every device as this is made, and each one that is added or comes on after that. Call inside a reactive root. */
export function createCheckUps(state: DevicesState, devices: () => Devices) {
  const [all, setAll] = createSignal<Record<string, Checked>>({});
  const [hasMac, setHasMac] = createSignal(false);
  const latest = new Map<string, number>();

  const change = (key: string, next: Partial<Checked>) =>
    setAll((all) => ({ ...all, [key]: { ...(all[key] ?? { busy: false }), ...next } }));

  async function check(of: CheckedDevice) {
    const key = keyOf(of);
    const mine = (latest.get(key) ?? 0) + 1;
    latest.set(key, mine);
    change(key, { busy: true });
    const next = await state.checkUp(of).then(
      ({ reached, last }): Partial<Checked> => ({ reached, last, problem: undefined }),
      (error: unknown): Partial<Checked> => ({ problem: messageOf(error) }),
    );
    // A device that went off and came back is asked anew, and the first answer can come last.
    if (latest.get(key) === mine) change(key, { ...next, busy: false });
  }

  // Shown until the new checks are through, and all there is of a device that is off.
  state.checkUps().then(
    (known) => {
      for (const { of, last } of known) {
        if (all()[keyOf(of)]?.last === undefined && last !== undefined) change(keyOf(of), { last });
        if (of.type !== "mac") continue;
        setHasMac(true);
        void check(of);
      }
    },
    () => {},
  );
  void check({ type: "here" });

  const online = () => devices().devices.flatMap((device) => (device.online ? [device.id] : []));
  createEffect(
    on(online, (now, before) => {
      for (const id of now) if (before?.includes(id) !== true) void check(paired(id));
    }),
  );

  return { of: (key: string): Checked | undefined => all()[key], hasMac, check, checkPaired: (id: string) => check(paired(id)) };
}
