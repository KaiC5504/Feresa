import { type JSX, Show } from "solid-js";
import { Icon, type IconName } from "../ui/Icon";
import type { Browsing } from "./browsing";
import type { Pages } from "./pages";
import { Popup } from "./Popup";
import type { PageAction, PageSound } from "./shell";
import { siteOf } from "./site";
import { Volume } from "./Volume";
import "./PageMenu.css";

/** The menu at the end of the address row. */
export function PageMenu(props: {
  id: string;
  pages: Pages;
  browsing: Browsing;
  anchor(): HTMLElement;
  act(action: PageAction): void;
  onSound(sound: PageSound): void;
}) {
  const page = () => props.pages.of(props.id);
  const none = () => page() === undefined;
  const zoom = () => `${Math.round((page()?.zoom ?? 1) * 100)} %`;
  const site = () => siteOf(page()?.url ?? "");
  return (
    <Popup label="Browser menu" menu anchor={props.anchor} browsing={props.browsing}>
      <Item icon="find" label="Find" keys="Control+F" disabled={none()} onClick={() => props.browsing.find.open()} />
      <div class="page-menu-item in-row page-menu-zoom" role="group" aria-label="Zoom">
        <Icon name="zoom" />
        <span class="page-menu-label">Zoom</span>
        <ZoomButton label="Zoom out" disabled={none()} onClick={() => props.act("zoom_out")}>
          <Icon name="minimize" />
        </ZoomButton>
        <ZoomButton label={`Reset zoom, now ${zoom()}`} disabled={none()} onClick={() => props.act("zoom_reset")}>
          {zoom()}
        </ZoomButton>
        <ZoomButton label="Zoom in" disabled={none()} onClick={() => props.act("zoom_in")}>
          <Icon name="plus" />
        </ZoomButton>
      </div>
      <Volume sound={props.pages.soundOf(props.id)} inMenu disabled={none()} onChange={props.onSound} />
      <hr />
      <Item icon="history" label="History" onClick={() => props.browsing.open("history")} />
      <Item icon="star" label="Bookmarks" onClick={() => props.browsing.open("bookmarks")} />
      <Item icon="download" label="Downloads" onClick={() => props.browsing.open("downloads")} />
      <hr />
      <Item icon="file" label="Open file" onClick={() => void props.browsing.openFile()} />
      <Item icon="key" label="Cookies from Chrome" onClick={() => props.browsing.fromChrome()} />
      <Item icon="cookie" label="Clear cookies" onClick={() => props.browsing.ask({ kind: "cookies", site: site() })} />
      <Item
        icon="code"
        label="Developer tools"
        keys="F12"
        disabled={none()}
        onClick={() => {
          props.browsing.close();
          props.browsing.tools.toggle(props.id);
        }}
      />
    </Popup>
  );
}

function ZoomButton(props: { label: string; disabled: boolean; onClick(): void; children: JSX.Element }) {
  return (
    <button
      type="button"
      role="menuitem"
      tabindex="-1"
      aria-label={props.label}
      title={props.label}
      disabled={props.disabled}
      onClick={() => props.onClick()}
    >
      {props.children}
    </button>
  );
}

/** One entry of a menu in the address row. */
export function Item(props: { icon: IconName; label: string; keys?: string; note?: string; checked?: boolean; disabled?: boolean; onClick(): void }) {
  return (
    <button
      type="button"
      class="page-menu-item in-row"
      role={props.checked === undefined ? "menuitem" : "menuitemradio"}
      aria-checked={props.checked}
      tabindex="-1"
      aria-keyshortcuts={props.keys}
      disabled={props.disabled}
      onClick={() => props.onClick()}
    >
      <Icon name={props.icon} />
      <span class="page-menu-label">{props.label}</span>
      <Show when={props.keys}>
        <kbd aria-hidden="true">{props.keys?.replace("Control+", "Ctrl+")}</kbd>
      </Show>
      <Show when={props.note}>
        <span class="page-menu-note">{props.note}</span>
      </Show>
    </button>
  );
}
