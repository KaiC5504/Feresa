import type { UpdateReady, UpdateShell } from "../shell/host";

/** Nothing is staged until `stage` says so. */
export function createFakeUpdates(): UpdateShell & { stage(ready: UpdateReady | null): void } {
  let staged: UpdateReady | null = null;
  const handlers = new Set<(ready: UpdateReady | null) => void>();
  return {
    stage(ready) {
      staged = ready;
      for (const handler of handlers) handler(ready);
    },
    updateStatus: async () => staged,
    onUpdateReady(handler) {
      handlers.add(handler);
      return () => handlers.delete(handler);
    },
    onUpdateAsked: () => () => {},
    swapUpdate: async (offered) => offered.seamless,
    nextCore: async () => ({ pid: 1, port: 1, token: "" }),
    coreChanged: async () => {},
    undoUpdate: async () => {},
    relaunch: async () => {},
    swapInterface: async (_withCore, handOver) => handOver(),
    updateSettled: async () => {},
    pageReady: async () => {},
  };
}
