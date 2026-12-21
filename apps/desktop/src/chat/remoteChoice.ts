const key = (threadId: string) => `feresa.remote.${threadId}`;

/**
 * Whether Remote Control is wanted in this chat: the owner's choice in it, else on, as the core
 * turns it on for a Claude chat by default. The core keeps the same choice; this copy only lets the
 * button show it before the agent has started.
 */
export function remoteWanted(threadId: string): boolean {
  try {
    const stored = localStorage.getItem(key(threadId));
    return stored === null ? true : stored === "true";
  } catch {
    return true;
  }
}

export function chooseRemote(threadId: string, on: boolean): void {
  try {
    localStorage.setItem(key(threadId), String(on));
  } catch {
    // A full storage only costs the button its memory of the choice.
  }
}
