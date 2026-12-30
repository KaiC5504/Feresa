import { fireEvent, render } from "@solidjs/testing-library";
import { App } from "../App";
import { settle } from "../chat/testing";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection, type FakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import type { Move } from "../protocol/Move";
import type { MovePhase } from "../protocol/MovePhase";
import type { Session } from "../protocol/Session";
import type { SessionPlace } from "../protocol/SessionPlace";
import type { AppShell, PickerShell, UpdateShell } from "../shell/host";
import type { Dial } from "./hub";

export type Seed = Parameters<typeof createFakeConnection>[0];

export const LAPTOP = "5f0c".repeat(16);
export const CHAT = "toast-claude";

export async function open(seed: Partial<Seed> = {}, selected = "toast", shell?: Partial<AppShell>, updates?: UpdateShell, dial?: Dial, disk?: PickerShell) {
  localStorage.setItem("feresa.session", selected);
  const conn = createFakeConnection({ ...fixtures, ...seed });
  const view = render(() => (
    <ConnectionContext.Provider value={conn}>
      <App shell={shell as AppShell | undefined} updates={updates} dial={dial} disk={disk} />
    </ConnectionContext.Provider>
  ));
  await settle();
  await settle();
  return { conn, view };
}

export const called = (conn: FakeConnection, method: string) => conn.calls.filter((c) => c.method === method);

export const moveOf = (phase: MovePhase, extra: Partial<Move> = {}): Move => ({
  id: "m1",
  session_id: "toast",
  device_id: LAPTOP,
  device: "Laptop",
  phase,
  updated_ms: Date.now(),
  left_out: [],
  ...extra,
});

export const placed = (place: SessionPlace | undefined, id = "toast"): Session[] =>
  fixtures.sessions.map((s) => (s.id === id && place !== undefined ? { ...s, place } : s));
/** Every session at rest but the ones named, so only they count as at work. */
export const resting = (working: string[] = [], sessions: Session[] = fixtures.sessions) =>
  sessions.map((s) => ({ ...s, status: working.includes(s.id) ? ("running" as const) : ("idle" as const) }));
export const sessionAt = (place: SessionPlace | undefined, id = "toast") => placed(place, id).find((s) => s.id === id)!;

export const moved: SessionPlace = { type: "moved", device_id: LAPTOP, device: "Laptop" };
export const card = () => document.querySelector(".path-card");
export const box = () => document.querySelector<HTMLTextAreaElement>(".composer-input");
export const row = (view: ReturnType<typeof render>, name: RegExp) => view.getByRole("option", { name });
export const SHUT_DOWN = /You can shut this PC down/;

/** What each tile of the Devices page says. */
export const tiles = () => [...document.querySelectorAll(".device-tile")].map((tile) => tile.textContent);
/** Opens what is behind a device's tile. */
export async function openDevice(name: string) {
  const all = [...document.querySelectorAll<HTMLElement>(".device-tile")];
  const tile = all.find((it) => it.querySelector(".device-name")!.textContent === name)!;
  tile.focus();
  fireEvent.click(tile);
  await settle();
  await settle();
}

export async function menuOf(view: ReturnType<typeof render>, name: RegExp) {
  fireEvent.contextMenu(row(view, name), { clientX: 5, clientY: 5 });
  await settle();
  return view.getByRole("menu");
}
