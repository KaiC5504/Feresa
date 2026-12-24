import { createEffect, createSignal, on, onCleanup } from "solid-js";
import type { Connection } from "../client/connection";
import type { SshTransfer } from "../protocol/SshTransfer";
import { createHostTree, type HostTree } from "./tree";

const USED_KEY = "feresa.hosts";
/** How long a transfer that worked still shows. */
const DONE_MS = 6_000;

function readUsed(): Record<string, number> {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(USED_KEY) ?? "{}");
    if (saved === null || typeof saved !== "object" || Array.isArray(saved)) return {};
    return Object.fromEntries(Object.entries(saved).filter(([, at]) => typeof at === "number"));
  } catch {
    return {};
  }
}

/** What the window knows of the SSH hosts, whichever tab is in front. */
export function createHosts(conn: Connection) {
  const [names, setNames] = createSignal<string[]>([]);
  const [used, setUsed] = createSignal(readUsed());
  const [transfers, setTransfers] = createSignal<SshTransfer[]>([]);
  /** By terminal, so a tab comes back the way it was left. */
  const trees = new Map<string, HostTree>();
  const timers = new Set<ReturnType<typeof setTimeout>>();

  const dismiss = (id: string) => setTransfers((all) => all.filter((one) => one.id !== id));

  function take(transfer: SshTransfer) {
    if (transfer.state === "stopped") return void dismiss(transfer.id);
    setTransfers((all) =>
      all.some((one) => one.id === transfer.id)
        ? all.map((one) => (one.id === transfer.id ? transfer : one))
        : [...all, transfer],
    );
    if (transfer.state !== "done") return;
    if (transfer.way === "send") {
      for (const tree of trees.values()) if (tree.host === transfer.host) tree.refresh(transfer.folder);
    }
    const timer = setTimeout(() => {
      timers.delete(timer);
      dismiss(transfer.id);
    }, DONE_MS);
    timers.add(timer);
  }

  onCleanup(conn.on("ssh.transfer", take));
  onCleanup(
    conn.on("terminal.removed", ({ terminal_id }) => {
      trees.get(terminal_id)?.dispose();
      trees.delete(terminal_id);
    }),
  );
  onCleanup(() => {
    for (const timer of timers) clearTimeout(timer);
    for (const tree of trees.values()) tree.dispose();
  });
  const look = () => void conn.request("ssh.hosts", {}).then(setNames, () => {});
  /** Those under way, also from before this window or this connection. */
  async function catchUp() {
    const before = transfers();
    const all = await conn.request("ssh.transfers", {});
    all.forEach(take);
    const ended = (one: SshTransfer) => one.state === "running" && before.includes(one) && !all.some(({ id }) => id === one.id);
    setTransfers((now) => now.filter((one) => !ended(one)));
  }
  createEffect(
    on(conn.state, (state) => {
      if (state !== "open") return;
      look();
      catchUp().catch(() => {});
    }),
  );
  // Back from the editor that may have changed the settings.
  window.addEventListener("focus", look);
  onCleanup(() => window.removeEventListener("focus", look));

  return {
    /** The ones used last first, then as the settings have them. */
    names: () => {
      const at = used();
      return names().toSorted((a, b) => (at[b] ?? 0) - (at[a] ?? 0));
    },
    opened(host: string) {
      setUsed((all) => ({ ...all, [host]: Date.now() }));
      try {
        localStorage.setItem(USED_KEY, JSON.stringify(used()));
      } catch {
        // A full or blocked storage only forgets the order for the next start.
      }
    },
    treeOf(terminalId: string, host: string): HostTree {
      let tree = trees.get(terminalId);
      if (tree === undefined) trees.set(terminalId, (tree = createHostTree(conn, host)));
      return tree;
    },
    transfersOf: (host: string) => transfers().filter((one) => one.host === host),
    dismiss,
    stop(id: string) {
      // One that ended just now is gone from the core, and its last word is on the way.
      conn.request("ssh.transfer_stop", { id }).catch(() => {});
    },
  };
}

export type Hosts = ReturnType<typeof createHosts>;
