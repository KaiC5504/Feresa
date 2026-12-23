import { For, Match, Show, Switch } from "solid-js";
import { createResizable } from "../../shell/resize";
import { Icon, type IconName } from "../../ui/Icon";
import type { Tools, ToolTab } from "../tools";
import { ConsolePane } from "./ConsolePane";
import { ElementsPane } from "./ElementsPane";
import { NetworkPane } from "./NetworkPane";
import "./ToolsPanel.css";

const TABS: [ToolTab, string][] = [
  ["elements", "Elements"],
  ["console", "Console"],
  ["network", "Network"],
];

/** The developer tools of the page in front, at its right or under it. */
export function ToolsPanel(props: { page: string; tools: Tools; onEdge(): void; onReload(): void }) {
  const mine = props.tools.of(props.page);
  const width = createResizable({ key: "feresa.tools.w", min: 320, max: 1400, initial: 560, edge: "left" });
  const height = createResizable({ key: "feresa.tools.h", min: 160, max: 1000, initial: 320, edge: "top" });
  const isRight = () => props.tools.side() === "right";
  const inspecting = () => mine.picking() !== undefined;
  const inspect = () => {
    if (inspecting()) return props.tools.stopPicking(props.page);
    void props.tools.pick(props.page, (node) => {
      mine.setTab("elements");
      void mine.elements.reveal(node).catch(() => {});
    });
  };
  return (
    <section
      class="tools"
      aria-label="Developer tools"
      style={isRight() ? { width: `${width.width()}px` } : { height: `${height.width()}px` }}
    >
      <Show when={isRight()} fallback={<height.Handle label="Resize the developer tools" class="tools-handle-top" />}>
        <width.Handle label="Resize the developer tools" class="tools-handle-left" />
      </Show>
      <div class="tools-head">
        <ToolButton icon="pick" label="Pick an element" pressed={inspecting()} onClick={inspect} />
        <div class="tools-tabs" role="tablist" aria-label="Developer tools">
          <For each={TABS}>
            {([tab, name]) => (
              <button
                type="button"
                role="tab"
                class="tools-tab"
                aria-selected={mine.tab() === tab}
                onClick={() => mine.setTab(tab)}
              >
                {name}
                <Show when={tab === "console" && mine.console.errors().length > 0}>
                  <span class="tools-count">{Math.min(mine.console.errors().length, 99)}</span>
                </Show>
              </button>
            )}
          </For>
        </div>
        <ToolButton icon="program" label={`Open ${props.tools.engine}'s tools`} onClick={() => props.onEdge()} />
        <ToolButton
          icon={isRight() ? "dock-bottom" : "dock-right"}
          label={isRight() ? "Move to the bottom" : "Move to the right"}
          onClick={() => props.tools.move()}
        />
        <ToolButton icon="close" label="Close developer tools" keys="F12" onClick={() => props.tools.toggle(props.page)} />
      </div>
      <Switch>
        <Match when={mine.tab() === "elements"}>
          <ElementsPane elements={mine.elements} />
        </Match>
        <Match when={mine.tab() === "console"}>
          <ConsolePane console={mine.console} />
        </Match>
        <Match when={mine.tab() === "network"}>
          <NetworkPane network={mine.network} onReload={props.onReload} />
        </Match>
      </Switch>
    </section>
  );
}

export function ToolButton(props: { icon: IconName; label: string; keys?: string; pressed?: boolean; onClick(): void }) {
  return (
    <button
      type="button"
      class="tools-button"
      aria-label={props.label}
      aria-keyshortcuts={props.keys}
      aria-pressed={props.pressed}
      title={props.label}
      onClick={() => props.onClick()}
    >
      <Icon name={props.icon} />
    </button>
  );
}

export function FilterBox(props: { label: string; value: string; onInput(text: string): void }) {
  return (
    <label class="page-search tools-filter">
      <Icon name="find" />
      <input
        type="text"
        aria-label={props.label}
        placeholder="Filter"
        autocomplete="off"
        spellcheck={false}
        value={props.value}
        onInput={(event) => props.onInput(event.currentTarget.value)}
      />
    </label>
  );
}
