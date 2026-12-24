import type { AgentKind } from "../protocol/AgentKind";
import type { AppState } from "../state/app";
import type { MenuEntry } from "./Menu";
import type { Attempt } from "./Notice";

export const agentNames: Record<AgentKind, string> = { claude: "Claude Code", codex: "Codex" };

/** Starts a chat in the session in view. */
export function createNewChat(state: AppState, attempt: Attempt) {
  return (agent: AgentKind = "claude") => {
    const session = state.selectedSession();
    if (session === undefined || session.place !== undefined) return Promise.resolve();
    return attempt("Could not start a new chat.", () => state.newChat(session.id, agent));
  };
}

/** Opens a terminal in the session in view. */
export function createNewTerminal(state: AppState, attempt: Attempt) {
  return () => {
    const session = state.selectedSession();
    if (session === undefined || session.place !== undefined) return Promise.resolve();
    return attempt("Could not open a terminal.", () => state.openTerminal(session.id));
  };
}

/**
 * What the tab strip's add button offers: a chat, a terminal here or on a host, a page and the simulator where there are any, then
 * the session's closed chats; only those while it is not here, or its device not `reached`.
 */
export function newTabEntries(
  state: AppState,
  newChat: (agent: AgentKind) => void,
  newTerminal: () => void,
  openHosts?: () => void,
  newPage?: () => void,
  openSimulator?: () => void,
  reached = true,
): MenuEntry[] {
  const closed = state.closedTabs();
  const here = reached && state.selectedSession()?.place === undefined;
  const fresh: MenuEntry[] = [
    { label: agentNames.claude, onSelect: () => newChat("claude") },
    { label: "Terminal", onSelect: newTerminal },
    ...(openHosts === undefined ? [] : [{ label: "SSH host", onSelect: openHosts }]),
    ...(newPage === undefined ? [] : [{ label: "Browser page", onSelect: newPage }]),
    ...(openSimulator === undefined ? [] : [{ label: "iOS simulator", onSelect: openSimulator }]),
  ];
  return [
    ...(here ? fresh : []),
    ...(closed.length === 0 ? [] : [{ heading: "Closed chats" }]),
    ...closed.map((thread) => ({ label: thread.title, onSelect: () => state.openTab(thread.id) })),
  ];
}
