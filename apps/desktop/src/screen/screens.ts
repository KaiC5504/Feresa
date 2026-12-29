import { createEffect, createMemo, createSignal, on, onCleanup } from "solid-js";
import type { AppState } from "../state/app";
import type { DevicesState } from "../state/devices";
import { readStored, writeStored } from "../state/stored";
import { createDeviceScreen, type DeviceScreen } from "./device";
import type { ScreenShell } from "./shell";

const WISHES_KEY = "feresa.screens";
/** How the owner wants a device's screen. */
type Wish = { ownScreen?: boolean; real?: boolean };

/** The screens of other devices that the sessions' tabs show. Call inside a reactive root. */
export function createScreens(shell: ScreenShell, state: AppState, devices: DevicesState) {
  const held = new Map<string, DeviceScreen>();
  const [wishes, setWishes] = createSignal(readStored<Record<string, Wish>>(WISHES_KEY, {}));
  const [seen, setSeen] = createSignal(false);
  onCleanup(shell.onSeen(setSeen));

  function wish(deviceId: string, change: Wish) {
    const now = setWishes((all) => ({ ...all, [deviceId]: { ...all[deviceId], ...change } }));
    writeStored(WISHES_KEY, JSON.stringify(now));
  }

  const nameOf = (deviceId: string) => devices.device(deviceId)?.name ?? "The other computer";
  const ownScreen = (deviceId: string) => wishes()[deviceId]?.ownScreen === true;

  /** Connects only once somebody looks. */
  function of(deviceId: string): DeviceScreen {
    let one = held.get(deviceId);
    if (one === undefined) {
      one = createDeviceScreen(deviceId, shell, () => ({
        from: devices.devices()?.name ?? "Feresa",
        ownScreen: ownScreen(deviceId),
      }));
      held.set(deviceId, one);
    }
    return one;
  }

  createEffect(() => {
    if (state.lists().state !== "ready") return;
    const wanted = state.screensShown();
    for (const [id, one] of held) {
      if (wanted.includes(id)) continue;
      held.delete(id);
      one.close();
    }
  });
  const online = createMemo(() => (devices.devices()?.devices ?? []).filter((one) => one.online).map(({ id }) => id));
  createEffect(
    on(online, (now, before = []) => {
      for (const [id, one] of held) if (one.state().is === "away" && now.includes(id) && !before.includes(id)) one.open();
    }),
  );
  onCleanup(() => held.forEach((one) => one.close()));

  return {
    of,
    /** Only one that is in use already. */
    known: (deviceId: string) => held.get(deviceId),
    nameOf,
    seen,
    save: shell.save,
    /** Those that can be shown, for the + menu. */
    offered: () => (devices.devices()?.devices ?? []).map(({ id, name }) => ({ id, name })),
    ownScreen,
    setOwnScreen(deviceId: string, on: boolean) {
      wish(deviceId, { ownScreen: on });
      of(deviceId).send({ ask: "own_screen", on });
    },
    /** Whether each of its pixels is one of this screen's, rather than all of it in view. */
    isReal: (deviceId: string) => wishes()[deviceId]?.real === true,
    setReal: (deviceId: string, real: boolean) => wish(deviceId, { real }),
  };
}

export type Screens = ReturnType<typeof createScreens>;
