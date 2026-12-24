import type { AgentKind } from "../protocol/AgentKind";
import type { AppState } from "../state/app";
import { Icon, type IconName } from "../ui/Icon";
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
 * What the tab strip's add button offers: a chat, a terminal, a page and the simulator where there are any, the SSH
 * hosts, then the session's closed chats; only those while it is not here, or its device not `reached`.
 */
export function newTabEntries(
  state: AppState,
  offers: {
    newChat(): void;
    newTerminal(): void;
    newPage?(): void;
    openSimulator?(): void;
    hosts?: string[];
    openHost?(host: string): void;
    reached?: boolean;
  },
): MenuEntry[] {
  const { newPage, openSimulator, hosts = [], reached = true } = offers;
  const entry = (icon: IconName, label: string, onSelect: () => void): MenuEntry => ({
    label,
    icon: () => <Icon name={icon} />,
    onSelect,
  });
  const part = (heading: string, entries: MenuEntry[]): MenuEntry[] =>
    entries.length === 0 ? [] : [{ line: true }, { heading }, ...entries];
  const closed = part(
    "Closed chats",
    state.closedTabs().map((thread) => entry("chat", thread.title, () => state.openTab(thread.id))),
  );
  if (!reached || state.selectedSession()?.place !== undefined) return closed.slice(1);
  return [
    entry("chat", "Chat", offers.newChat),
    entry("prompt", "Terminal", offers.newTerminal),
    ...(newPage === undefined ? [] : [entry("globe", "Browser page", newPage)]),
    ...(openSimulator === undefined ? [] : [entry("phone", "iOS simulator", openSimulator)]),
    ...part("SSH hosts", hosts.map((host) => entry("server", host, () => offers.openHost?.(host)))),
    ...closed,
  ];
}
