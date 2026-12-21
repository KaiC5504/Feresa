import type { AgentKind } from "../../protocol/AgentKind";
import type { ThreadMeta } from "../../protocol/ThreadMeta";
import { ClaudeMark } from "../ClaudeMark";
import { ChatIcon } from "../icons";
import { Menu, type MenuGroup } from "./Menu";

/** Picking the agent, offered only before a session exists. */
export type AgentPick = { ready: readonly AgentKind[]; onPick(agent: AgentKind): void };

const AGENTS: { id: AgentKind; label: string }[] = [
  { id: "claude", label: "Claude" },
  { id: "codex", label: "Codex" },
];
// The menu keys rows by id across its groups, so an agent row must never share an id with a model.
const rowId = (agent: AgentKind) => `agent-${agent}`;

export function ModelPicker(props: {
  meta: ThreadMeta;
  agent: AgentKind;
  agentPick?: AgentPick;
  onModel(model: string, effort?: string): void;
}) {
  const label = () => {
    const meta = props.meta;
    // With no pick yet and no report, the chat starts on Claude Code's own default model.
    const model = meta.models.find((m) => m.id === meta.model)?.label ?? meta.model ?? "Default";
    const effort = meta.efforts.find((e) => e.id === meta.effort)?.label;
    return effort === undefined ? model : `${model} ${effort}`;
  };
  const agentGroup = (pick: AgentPick): MenuGroup => ({
    label: "Agent",
    choices: AGENTS.map((a) => ({ id: rowId(a.id), label: a.label })),
    current: rowId(props.agent),
    disabled: AGENTS.filter((a) => !pick.ready.includes(a.id)).map((a) => rowId(a.id)),
    onPick: (id) => {
      const picked = AGENTS.find((a) => rowId(a.id) === id)?.id;
      if (picked !== undefined && pick.ready.includes(picked)) pick.onPick(picked);
    },
  });
  const modelGroup = (): MenuGroup => {
    const meta = props.meta;
    if (meta.models.length === 0) {
      return { choices: [{ id: "waiting", label: "Models appear once Claude starts" }], disabled: ["waiting"], onPick: () => {} };
    }
    return {
      label: "Model",
      choices: meta.models,
      current: meta.model,
      onPick: (id) => props.onModel(id, meta.effort),
      submenu: (id) => {
        const efforts = id === meta.model ? meta.efforts : meta.model_efforts?.find((m) => m.model === id)?.efforts;
        if (efforts === undefined) return undefined;
        // Another model is marked with the effort picking it alone would keep, when it takes that level.
        const current = efforts.some((e) => e.id === meta.effort) ? meta.effort : undefined;
        return { name: "Effort", choices: efforts, current, onPick: (effort) => props.onModel(id, effort) };
      },
    };
  };
  const groups = () => (props.agentPick === undefined ? [modelGroup()] : [agentGroup(props.agentPick), modelGroup()]);
  const icon = () => (props.agent === "codex" ? <ChatIcon name="terminal" /> : <ClaudeMark />);
  return <Menu name="Model" label={label()} icon={icon()} end groups={groups()} />;
}
