import { type Accessor, type Context, createContext, createEffect, createSignal, onCleanup, useContext } from "solid-js";
import { createStore, reconcile } from "solid-js/store";
import type { Connection } from "../client/connection";
import { watchWhileVisible } from "../client/watch";
import type { BusyDevice } from "../protocol/BusyDevice";
import type { DeviceTasks } from "../protocol/DeviceTasks";
import type { DeviceTaskId } from "../protocol/DeviceTaskId";
import type { SessionId } from "../protocol/SessionId";

const FOLDED_KEY = "feresa.deviceStrip";

/** What runs on the other devices for this one, for the strip over every chat's message box. */
export type DeviceTasksEnv = {
  /** Keeps the last ones after `busy` is false, so the strip has something in it while it goes. */
  devices: BusyDevice[];
  busy: Accessor<boolean>;
  /** The devices whose commands run here. */
  helping: Accessor<string[]>;
  now: Accessor<number>;
  folded: Accessor<boolean>;
  setFolded(folded: boolean): void;
  stop(id: DeviceTaskId): Promise<unknown>;
  sessionTitle(id: SessionId): string | undefined;
};

export const DeviceTasksContext: Context<DeviceTasksEnv | undefined> = createContext<DeviceTasksEnv>();

export const useDeviceTasks = () => useContext(DeviceTasksContext);

export function createDeviceTasks(conn: Connection, sessionTitle: DeviceTasksEnv["sessionTitle"]): DeviceTasksEnv {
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
  onCleanup(conn.on("device.tasks_changed", take));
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
    devices,
    busy,
    helping,
    now,
    folded,
    setFolded(next) {
      setFolded(next);
      localStorage.setItem(FOLDED_KEY, next ? "folded" : "open");
    },
    stop: (task_id) => conn.request("device.stop_task", { task_id }),
    sessionTitle,
  };
}
