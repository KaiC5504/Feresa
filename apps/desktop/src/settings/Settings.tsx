import { type Component, createSignal, createUniqueId, For, type JSX, type Signal } from "solid-js";
import { Dynamic } from "solid-js/web";
import { ChatIcon } from "../chat/icons";
import { Modal } from "../flows/Modal";
import type { Appearance } from "../state/appearance";
import { Icon } from "../ui/Icon";
import { IconButton } from "../ui/IconButton";
import { AppearanceSettings, BackToDefaults } from "./AppearanceSettings";
import { SkillSettings } from "./SkillSettings";
import "./Settings.css";

/** What a category may need of the window around it. */
export type CategoryProps = {
  appearance: Appearance;
  /** While it is set, the settings cannot be closed or go to another category. */
  busy: Signal<boolean>;
  /** Brings the window back in front of what Windows has asked. */
  toFront(): Promise<void>;
};

type Category = {
  id: string;
  name: string;
  mark(): JSX.Element;
  /** Scrolls by itself. */
  Content: Component<CategoryProps>;
  /** Beside its title. */
  Action?: Component<CategoryProps>;
};

const CATEGORIES = [
  { id: "appearance", name: "Appearance", mark: () => <Icon name="sliders" />, Content: AppearanceSettings, Action: BackToDefaults },
  { id: "skills", name: "Skills", mark: () => <ChatIcon name="skill" />, Content: SkillSettings },
] as const satisfies readonly Category[];

export type CategoryId = (typeof CATEGORIES)[number]["id"];

export function SettingsDialog(props: {
  first: CategoryId;
  appearance: Appearance;
  toFront(): Promise<void>;
  onClose(): void;
}) {
  const [open, setOpen] = createSignal<CategoryId>(props.first);
  const busy = createSignal(false);
  const shown = (): Category => CATEGORIES.find(({ id }) => id === open())!;
  const given: CategoryProps = { appearance: props.appearance, busy, toFront: () => props.toFront() };
  const titleId = createUniqueId();

  return (
    <Modal class="settings" labelledBy={titleId} busy={busy[0]()} onClose={props.onClose}>
      <nav class="settings-rail" aria-labelledby={titleId}>
        <h2 id={titleId}>Settings</h2>
        <For each={CATEGORIES}>
          {(category) => (
            <button
              type="button"
              class="settings-category ui-row"
              aria-label={category.name}
              aria-current={open() === category.id ? "page" : undefined}
              data-autofocus={props.first === category.id ? "" : undefined}
              disabled={busy[0]()}
              onClick={() => setOpen(category.id)}
            >
              {category.mark()}
              <span>{category.name}</span>
            </button>
          )}
        </For>
      </nav>
      <section class="settings-main ui-stack ui-grow" aria-label={shown().name}>
        <div class="settings-head ui-row">
          <h3 class="ui-grow">{shown().name}</h3>
          <Dynamic component={shown().Action} {...given} />
          <IconButton label="Close" icon="close" unhinted disabled={busy[0]()} onClick={() => props.onClose()} />
        </div>
        <Dynamic component={shown().Content} {...given} />
      </section>
    </Modal>
  );
}
