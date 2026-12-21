import type { ThreadMeta } from "../../protocol/ThreadMeta";
import { ChatIcon } from "../icons";
import { Menu } from "./Menu";

const capitalised = (id?: string) => (id === undefined ? undefined : id.charAt(0).toUpperCase() + id.slice(1));

export function ModePicker(props: { meta: ThreadMeta; onMode(mode: string): void }) {
  const label = () => props.meta.modes.find((m) => m.id === props.meta.mode)?.label ?? capitalised(props.meta.mode) ?? "Default";
  return (
    <Menu
      name="Mode"
      quiet
      end
      label={label()}
      icon={<ChatIcon name="shield" />}
      groups={[{ choices: props.meta.modes, current: props.meta.mode, onPick: (id) => props.onMode(id) }]}
    />
  );
}
