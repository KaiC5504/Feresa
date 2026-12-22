import { createEffect, createSignal, For, onCleanup, onMount, Show } from "solid-js";
import { Button } from "../ui/Button";
import { Icon, type IconName } from "../ui/Icon";
import type { Browsing } from "./browsing";
import { DownloadRow } from "./DownloadRow";
import { goesOn, type ListedDownload } from "./downloads";
import { Middle } from "./Entry";
import type { PageAsk, SitePermission } from "./shell";
import { plain, shownSite } from "./site";
import "./Cards.css";

const DONE_MS = 6_000;
const MOST_ASKS = 3;
const MOST_DOWNLOADS = 3;
const MOST_SCHEME = 24;

const WANTS: Record<SitePermission, { icon: IconName; to: string }> = {
  camera: { icon: "camera", to: "use your camera" },
  microphone: { icon: "microphone", to: "use your microphone" },
  location: { icon: "location", to: "know your location" },
  notifications: { icon: "bell", to: "send you notifications" },
  clipboard: { icon: "clipboard", to: "read your clipboard" },
};

/** What floats over the page at its top right: Find, then questions, then downloads. */
export function Cards(props: { page: string; browsing: Browsing }) {
  const asks = () => props.browsing.asksOf(props.page).slice(0, MOST_ASKS);
  const downloads = () => props.browsing.downloads;
  const more = () => downloads().cards().length - MOST_DOWNLOADS;
  // The lists and the menu open over the same corner, and hold what these say.
  const covered = () => {
    const popup = props.browsing.popup();
    return popup !== undefined && popup !== "site";
  };
  return (
    <div class="page-notes">
      <Show when={props.browsing.find.shown()}>
        <FindCard browsing={props.browsing} />
      </Show>
      <div class="page-notes-asks" role="status">
        <Show when={!covered()}>
          <For each={asks()}>{(ask) => <AskCard ask={ask} browsing={props.browsing} />}</For>
        </Show>
      </div>
      <Show when={!covered()}>
        <For each={downloads().cards().slice(0, MOST_DOWNLOADS)}>
          {(id) => (
            <Show when={downloads().of(id)}>
              {(download) => <DownloadCard download={download()} browsing={props.browsing} />}
            </Show>
          )}
        </For>
        <Show when={more() > 0}>
          <button type="button" class="popover page-note page-note-more" onClick={() => props.browsing.open("downloads")}>
            and {more()} more
          </button>
        </Show>
      </Show>
    </div>
  );
}

function IconButton(props: { icon: IconName; label: string; keys?: string; onClick(): void }) {
  return (
    <button
      type="button"
      class="page-note-button"
      aria-label={props.label}
      aria-keyshortcuts={props.keys}
      title={props.label}
      onClick={() => props.onClick()}
    >
      <Icon name={props.icon} />
    </button>
  );
}

function FindCard(props: { browsing: Browsing }) {
  let box!: HTMLInputElement;
  const find = () => props.browsing.find;
  const count = () => {
    const found = find().found();
    if (found === undefined) return "";
    return found.of === 0 ? "No match" : `${found.at} of ${found.of}`;
  };
  onMount(() => box.focus());
  return (
    <div
      class="popover page-note"
      role="search"
      onKeyDown={(event) => {
        if (event.isComposing) return;
        if (event.key === "Escape") find().close();
        else if (event.key === "Enter" && event.target === box) event.shiftKey ? find().previous() : find().next();
        else return;
        event.preventDefault();
      }}
    >
      <label class="page-search">
        <Icon name="find" />
        <input
          ref={box}
          class="page-find-box"
          type="text"
          aria-label="Find in page"
          autocomplete="off"
          spellcheck={false}
          value={find().text()}
          onInput={() => find().search(box.value)}
        />
      </label>
      <span class="page-find-count" role="status">
        {count()}
      </span>
      <IconButton icon="up" label="Previous" keys="Shift+Enter" onClick={() => find().previous()} />
      <IconButton icon="down" label="Next" keys="Enter" onClick={() => find().next()} />
      <IconButton icon="close" label="Close Find" keys="Escape" onClick={() => find().close()} />
    </div>
  );
}

function AskCard(props: { ask: PageAsk; browsing: Browsing }) {
  const says = (): { icon: IconName; wants: string } => {
    const { ask } = props;
    if (ask.kind === "permission") {
      const { icon, to } = WANTS[ask.permission];
      return { icon, wants: `wants to ${to}` };
    }
    const scheme = plain(ask.scheme);
    const shown = scheme.length > MOST_SCHEME ? `${scheme.slice(0, MOST_SCHEME)}…` : scheme;
    return { icon: "program", wants: `wants to open another program (${shown}:)` };
  };
  return (
    <div class="popover page-note" role="group" aria-label="Question from the page">
      <Icon name={says().icon} />
      <p class="page-note-text">
        <b>
          <Middle text={shownSite(props.ask.site)} host />
        </b>{" "}
        <span>{says().wants}</span>
      </p>
      <Button size="sm" onClick={() => props.browsing.answer(props.ask, false)}>
        Block
      </Button>
      <Button size="sm" kind="primary" onClick={() => props.browsing.answer(props.ask, true)}>
        Allow
      </Button>
    </div>
  );
}

function DownloadCard(props: { download: ListedDownload; browsing: Browsing }) {
  const [pointed, setPointed] = createSignal(false);
  const [focused, setFocused] = createSignal(false);
  const hide = () => props.browsing.downloads.hide(props.download.id);
  createEffect(() => {
    if (props.download.state !== "done" || pointed() || focused()) return;
    const timer = setTimeout(hide, DONE_MS);
    onCleanup(() => clearTimeout(timer));
  });
  return (
    <div
      class="popover page-note"
      onPointerEnter={() => setPointed(true)}
      onPointerLeave={() => setPointed(false)}
      onFocusIn={() => setFocused(true)}
      onFocusOut={() => setFocused(false)}
    >
      <DownloadRow download={props.download} browsing={props.browsing} />
      <IconButton
        icon="close"
        label={goesOn(props.download) ? "Hide" : "Close"}
        onClick={() => {
          hide();
          props.browsing.giveBack();
        }}
      />
    </div>
  );
}
