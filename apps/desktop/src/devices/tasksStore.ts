import { type Context, createContext, createEffect, createSignal, onCleanup, useContext } from "solid-js";
import { createStore, reconcile } from "solid-js/store";
import type { Connection } from "../client/connection";
import { onEvent, watchWhileVisible } from "../client/watch";
import type { BusyDevice } from "../protocol/BusyDevice";
import type { DeviceTasks } from "../protocol/DeviceTasks";
import type { DeviceTaskId } from "../protocol/DeviceTaskId";
import type { SessionId } from "../protocol/SessionId";

const FOLDED_KEY = "feresa.deviceStrip";

export type DeviceTasksEnv = ReturnType<typeof createDeviceTasks>;

export const DeviceTasksContext: Context<DeviceTasksEnv | undefined> = createContext<DeviceTasksEnv>();

export const useDeviceTasks = () => useContext(DeviceTasksContext);

/** What runs on the other devices for this one, for the strip over every chat's message box. */
export function createDeviceTasks(conn: Connection, sessionTitle: (id: SessionId) => string | undefined) {
  const [devices, setDevices] = createStore<BusyDevice[]>([]);
  const [busy, setBusy] = createSignal(false);
  const [helping, setHelping] = createSignal<string[]>([]);
  const [now, setNow] = createSignal(Date.now());
  const [folded, setFolded] = createSignal(localStorage.getItem(FOLDED_KEY) !== "open");

  function take(next: DeviceTasks) {
    if (next.devices.length > 0) {
      setNow(Date.now());
      setDevices(reconcile(next.devices));
    }
    setBusy(next.devices.length > 0);
    setHelping(next.helping);
  }
  onEvent(conn, "device.tasks_changed", take);
  watchWhileVisible(conn, async (on) => {
    const tasks = await conn.request("device.watch_tasks", { on });
    if (on) take(tasks);
  });
  createEffect(() => {
    if (!busy()) return;
    const timer = setInterval(() => setNow(Date.now()), 1000);
    onCleanup(() => clearInterval(timer));
  });

  return {
    /** Keeps the last ones after `busy` is false, so the strip has something in it while it goes. */
    devices,
    busy,
    /** The devices whose commands run here. */
    helping,
    now,
    folded,
    setFolded(next: boolean) {
      setFolded(next);
      localStorage.setItem(FOLDED_KEY, next ? "folded" : "open");
    },
    stop: (task_id: DeviceTaskId) => conn.request("device.stop_task", { task_id }),
    sessionTitle,
  };
}
