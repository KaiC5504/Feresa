import type { AgentKind } from "../protocol/AgentKind";
import type { AppState } from "../state/app";
import { Icon, type IconName } from "../ui/Icon";
import type { MenuGroup } from "./GroupMenu";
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
 * What the tab strip's add button offers, in groups; only the session's closed chats while it is not here, or its
 * device not `reached`.
 */
export function newTabMenu(
  state: AppState,
  offers: {
    newChat(): void;
    newTerminal(): void;
    newPage?(): void;
    openGodot?(): void;
    openSimulator?(): void;
    /** The computers whose screens can be shown. */
    screens?: { id: string; name: string }[];
    openScreen?(device: string): void;
    hosts?: string[];
    openHost?(host: string): void;
    reached?: boolean;
  },
): { groups: MenuGroup[] } | { entries: MenuEntry[] } {
  const { screens = [], hosts = [], reached = true } = offers;
  const entry = (icon: IconName, label: string, onSelect?: () => void): MenuEntry[] =>
    onSelect === undefined ? [] : [{ label, icon: () => <Icon name={icon} />, onSelect }];
  const part = (heading: string, entries: MenuEntry[]): MenuEntry[] =>
    entries.length === 0 ? [] : [{ heading }, ...entries];
  const closed = state.closedTabs().flatMap((thread) => entry("chat", thread.title, () => state.openTab(thread.id)));
  if (!reached || state.selectedSession()?.place !== undefined) return { entries: part("Closed chats", closed) };
  const groups: MenuGroup[] = [
    {
      label: "New",
      icon: "plus",
      entries: [
        ...entry("chat", "Chat", offers.newChat),
        ...entry("prompt", "Terminal", offers.newTerminal),
        ...entry("globe", "Browser", offers.newPage),
      ],
    },
    {
      label: "Apps",
      icon: "gamepad",
      entries: [
        ...entry("gamepad", "Godot", offers.openGodot),
        ...entry("phone", "Simulator", offers.openSimulator),
      ],
    },
    {
      label: "Devices",
      icon: "laptop",
      entries: [
        ...part("Screen", screens.flatMap(({ id, name }) => entry("laptop", name, () => offers.openScreen?.(id)))),
        ...part("SSH", hosts.flatMap((host) => entry("server", host, () => offers.openHost?.(host)))),
      ],
    },
    { label: "Closed", icon: "history", entries: closed },
  ];
  return { groups: groups.filter(({ entries }) => entries.length > 0) };
}
