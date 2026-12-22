const key = (threadId: string) => `feresa.remote.${threadId}`;

/**
 * The owner's choice of Remote Control in this chat, if they made one. The core keeps the same
 * choice; this copy only lets the button show it before the agent has started.
 */
export function remoteChoice(threadId: string): boolean | undefined {
  try {
    const stored = localStorage.getItem(key(threadId));
    return stored === null ? undefined : stored === "true";
  } catch {
    return undefined;
  }
}

export function chooseRemote(threadId: string, on: boolean): void {
  try {
    localStorage.setItem(key(threadId), String(on));
  } catch {
    // A full storage only costs the button its memory of the choice.
  }
}
