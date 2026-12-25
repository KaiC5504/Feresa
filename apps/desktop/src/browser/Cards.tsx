import { createEffect, createSignal, For, type JSX, onCleanup, onMount, Show } from "solid-js";
import { ClaudeMark } from "../chat/ClaudeMark";
import { Button } from "../ui/Button";
import { Icon, type IconName } from "../ui/Icon";
import type { Attempt } from "../flows/Notice";
import type { Browsing } from "./browsing";
import type { ClaudePages } from "./claude";
import { DownloadRow } from "./DownloadRow";
import type { Homecoming } from "./home";
import { goesOn, type ListedDownload } from "./downloads";
import type { Thing } from "./sending";
import type { Copied, PageAsk, SitePermission } from "./shell";
import { plain, shownOrigin } from "./site";
import type { ClaudeWork, ClaudeWorks } from "./works";
import "./Cards.css";

const DONE_MS = 6_000;
const MOST_ASKS = 3;
const MOST_DOWNLOADS = 3;
const MOST_SCHEME = 24;
/** Long enough that a press meant for something else, or the second of a double-click, answers nothing. */
const STEADY_MS = 500;

/** Set on a card as it is made, a question's with `question`. */
type Hold = (card: HTMLElement, question?: boolean) => void;

const WANTS: Record<SitePermission, { icon: IconName; to: string }> = {
  camera: { icon: "camera", to: "use your camera" },
  microphone: { icon: "microphone", to: "use your microphone" },
  location: { icon: "location", to: "know your location" },
  notifications: { icon: "bell", to: "send you notifications" },
  clipboard: { icon: "clipboard", to: "read your clipboard" },
};

/** Lets a card take no press until it has stood at one place for a while, as the press was meant for what was there. */
export function createHolds(column: () => HTMLElement): Hold {
  const looks = new Set<() => void>();
  const look = () => looks.forEach((one) => one());
  onMount(() => {
    // Every move of a card comes with a change of the column's height, of the page's area, or with a new card.
    const observer = new ResizeObserver(look);
    observer.observe(column());
    observer.observe(column().parentElement!);
    onCleanup(() => observer.disconnect());
  });

  return (card, question = false) => {
    let since = performance.now();
    let place: string | undefined;
    const start = () => (since = performance.now());
    // Where its buttons are, which stay there while its own text changes.
    const lookHere = () => {
      const { x, y, width } = card.getBoundingClientRect();
      const now = `${x + width} ${y}`;
      if (now !== place) start();
      place = now;
    };
    // A press or a key can close what stood over the card. Only a question restarts for one that did not.
    const elsewhere = (event: Event) => {
      if (card.contains(event.target as Node)) return;
      if (question || (event instanceof PointerEvent && isIn(card, event))) start();
    };
    const steady = () => {
      look();
      return performance.now() - since >= STEADY_MS;
    };
    /** The press that is going on began too soon, however late it lets go. */
    let early = false;
    const onPress = (event: Event) => {
      if (event instanceof KeyboardEvent) {
        if (!(event.target instanceof HTMLButtonElement) || (event.key !== "Enter" && event.key !== " ")) return;
        if (event.repeat) {
          // Each repeat of Enter would click the button again.
          if (event.key === "Enter") event.preventDefault();
          return;
        }
      }
      early = !steady();
      if (early && question) start();
    };
    const onClick = (event: Event) => {
      const meant = !early && steady();
      early = false;
      if (meant) return;
      if (question) start();
      event.preventDefault();
      event.stopPropagation();
    };
    card.addEventListener("pointerdown", onPress, true);
    card.addEventListener("keydown", onPress, true);
    card.addEventListener("click", onClick, true);
    onMount(() => {
      looks.add(lookHere);
      look();
      document.addEventListener("pointerdown", elsewhere, true);
      document.addEventListener("keydown", elsewhere, true);
    });
    onCleanup(() => {
      looks.delete(lookHere);
      document.removeEventListener("pointerdown", elsewhere, true);
      document.removeEventListener("keydown", elsewhere, true);
    });
  };
}

function isIn(card: HTMLElement, { clientX, clientY }: PointerEvent): boolean {
  const { x, y, width, height } = card.getBoundingClientRect();
  return clientX >= x && clientX < x + width && clientY >= y && clientY < y + height;
}

/** What floats over the page at its top right: Claude at work, then what is sent to the chat, then Find, then what came from Chrome, then questions, then downloads. */
export function Cards(props: { page: string; browsing: Browsing; claude: ClaudePages; homecoming?: Homecoming; attempt?: Attempt }) {
  const asks = () => props.browsing.asksOf(props.page).slice(0, MOST_ASKS);
  const downloads = () => props.browsing.downloads;
  const more = () => downloads().cards().length - MOST_DOWNLOADS;
  // The lists and the menu open over the same corner, and hold what these say.
  const covered = () => {
    const popup = props.browsing.popup();
    return popup !== undefined && popup !== "site";
  };
  let onDownloads = false;
  const below = new WeakMap<PageAsk, boolean>();
  /**
   * A question that comes while the pointer is on the downloads stands under them until it is answered, and any
   * after it too: one above would push a download's buttons under a pointer aimed at something else.
   */
  function standsBelow(ask: PageAsk): boolean {
    const stands =
      below.get(ask) ?? ((onDownloads && downloads().cards().length > 0) || asks().some((other) => below.get(other)));
    below.set(ask, stands);
    return stands;
  }
  let column!: HTMLDivElement;
  const hold = createHolds(() => column);
  return (
    <div class="page-notes" ref={column}>
      <Show when={!covered() && props.homecoming?.isOverdue()}>
        <ReloadCard hold={hold} onReload={() => void props.attempt?.("The page was not reloaded.", props.homecoming!.reload)} />
      </Show>
      <Show when={!covered() && props.claude.workIn(props.page)}>
        {(work) => <WorkCard label="Claude on this page" work={work()} hold={hold} claude={props.claude} browsing={props.browsing} />}
      </Show>
      <Show when={!covered() && props.browsing.tools.of(props.page).picking()}>
        <PickCard hold={hold} onStop={() => props.browsing.tools.stopPicking(props.page)} />
      </Show>
      <Show when={!covered() && props.browsing.sending.thing(props.page)} keyed>
        {(thing) => <SendCard thing={thing} page={props.page} hold={hold} browsing={props.browsing} />}
      </Show>
      <Show when={props.browsing.find.shown()}>
        <FindCard hold={hold} browsing={props.browsing} />
      </Show>
      <div class="page-notes-asks" role="status">
        <Show when={!covered() && props.browsing.copied()} keyed>
          {(copied) => <CopiedCard copied={copied} hold={hold} browsing={props.browsing} />}
        </Show>
        <Show when={!covered()}>
          <For each={asks()}>{(ask) => <AskCard ask={ask} last={standsBelow(ask)} hold={hold} browsing={props.browsing} />}</For>
        </Show>
      </div>
      <div
        class="page-notes-downloads"
        onPointerEnter={() => (onDownloads = true)}
        onPointerLeave={() => (onDownloads = false)}
      >
        <Show when={!covered()}>
          <For each={downloads().cards().slice(0, MOST_DOWNLOADS)}>
            {(id) => (
              <Show when={downloads().of(id)}>
                {(download) => <DownloadCard download={download()} hold={hold} browsing={props.browsing} />}
              </Show>
            )}
          </For>
          <Show when={more() > 0}>
            <button
              ref={(card) => hold(card)}
              type="button"
              class="popover page-note page-note-more"
              onClick={() => props.browsing.open("downloads")}
            >
              and {more()} more
            </button>
          </Show>
        </Show>
      </div>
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

type CardOf = Pick<Browsing, "claudeCard">;

/** Goes while it is shortened, with a `WorkLogo` in its place. */
export function WorkCard(props: {
  label: string;
  work: ClaudeWork;
  /** Only a command of Claude's is at work there, which cannot be kept from it. */
  command?: boolean;
  hold: Hold;
  claude: Pick<ClaudeWorks, "takeOver" | "giveBack" | "stop">;
  browsing: CardOf;
}) {
  return (
    <Show when={!props.browsing.claudeCard.short()}>
      <div
        ref={(card) => props.hold(card)}
        class="popover page-note"
        role="group"
        aria-label={props.label}
        // The keyboard stays with the simulator or the screen.
        onMouseDown={(event) => event.preventDefault()}
      >
        <ClaudeMark size={16} />
        <span class="page-note-what" title={props.work.what}>
          {props.work.what}
        </span>
        <Show when={!props.command}>
          <Show
            when={props.work.taken}
            fallback={
              <Button size="sm" onClick={() => props.claude.takeOver(props.work.place)}>
                Take over
              </Button>
            }
          >
            <Button size="sm" kind="primary" onClick={() => props.claude.giveBack(props.work.place)}>
              Give back
            </Button>
          </Show>
        </Show>
        <Show when={!props.work.over}>
          <Button size="sm" onClick={() => props.claude.stop(props.work)}>
            Stop
          </Button>
        </Show>
        <IconButton icon="up" label="Shorten" onClick={props.browsing.claudeCard.shorten} />
      </div>
    </Show>
  );
}

/** The shortened `WorkCard`, in the buttons around the page. A click opens the card again. */
export function WorkLogo(props: {
  work?: ClaudeWork;
  /** Beside the other buttons, which stay where they are when it comes and goes. */
  apart?: boolean;
  browsing: CardOf;
}) {
  return (
    <Show when={props.browsing.claudeCard.short() && props.work}>
      {(work) => (
        <button
          type="button"
          class="work-logo"
          classList={{ "is-apart": props.apart, "is-taken": work().taken }}
          aria-label="Show Claude's card"
          title={work().what}
          onClick={props.browsing.claudeCard.open}
        >
          <ClaudeMark size={16} />
        </button>
      )}
    </Show>
  );
}

/** The page has been in the window from before an update for as long as it may. */
function ReloadCard(props: { hold: Hold; onReload(): void }) {
  return (
    <div ref={(card) => props.hold(card)} class="popover page-note" role="group" aria-label="Page from before an update">
      <Icon name="reload" />
      <p class="page-note-text page-note-lines">
        <b>This page is still in the Feresa from before an update</b>
        <span>Reload brings it over. What plays or downloads in it stops.</span>
      </p>
      <Button size="sm" kind="primary" onClick={() => props.onReload()}>
        Reload
      </Button>
    </div>
  );
}

function FindCard(props: { hold: Hold; browsing: Browsing }) {
  let box!: HTMLInputElement;
  const find = () => props.browsing.find;
  const count = () => {
    const found = find().found();
    if (found === undefined) return "";
    if (found === "failed") return "Find failed";
    return found.of === 0 ? "No match" : `${found.at} of ${found.of}`;
  };
  onMount(() => box.focus());
  return (
    <div
      ref={(card) => props.hold(card)}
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

function PickCard(props: { hold: Hold; onStop(): void }) {
  return (
    <div ref={(card) => props.hold(card)} class="popover page-note" role="group" aria-label="Picking an element">
      <Icon name="pick" />
      <span class="page-note-what">Click something on the page</span>
      <Button size="sm" onClick={() => props.onStop()}>
        Cancel
      </Button>
    </div>
  );
}

/** What was taken from the page, and a line for the owner's words. */
export function SendCard(props: { thing: Thing; page: string; hold: Hold; browsing: Browsing }) {
  let box!: HTMLTextAreaElement;
  const sending = () => props.browsing.sending;
  const chat = () => sending().chatOf(props.page);
  const grow = () => {
    box.style.height = "auto";
    box.style.height = `${Math.min(box.scrollHeight, 120)}px`;
  };
  onMount(() => {
    grow();
    box.focus();
  });
  return (
    <div
      ref={(card) => props.hold(card)}
      class="popover page-note page-send"
      role="group"
      aria-label="Send to chat"
      onKeyDown={(event) => {
        if (event.isComposing) return;
        if (event.key === "Escape") sending().drop(props.page);
        else if (event.key === "Enter" && !event.shiftKey && event.target === box) {
          // A key still held from the menu that opened this sends nothing.
          if (!event.repeat) void sending().send(props.page);
        } else return;
        event.preventDefault();
        event.stopPropagation();
      }}
    >
      <div class="page-send-thing">
        <Show when={props.thing.picture} fallback={<Icon name={props.thing.icon} />}>
          {(picture) => <img src={`data:image/jpeg;base64,${picture()}`} alt="" />}
        </Show>
        <div class="page-send-what">
          <b>{props.thing.title}</b>
          <span>{props.thing.detail}</span>
        </div>
        <IconButton icon="close" label="Do not send" keys="Escape" onClick={() => sending().drop(props.page)} />
      </div>
      <div class="page-send-say">
        <textarea
          ref={box}
          rows="1"
          aria-label="Message to Claude"
          placeholder="What should Claude do with it?"
          readOnly={sending().sending()}
          value={sending().words(props.page)}
          onInput={() => {
            sending().setWords(props.page, box.value);
            grow();
          }}
        />
        <Button
          size="sm"
          kind="primary"
          disabled={chat() === undefined || sending().sending()}
          onClick={() => void sending().send(props.page)}
        >
          Send
        </Button>
      </div>
      <p class="page-send-to">{chat() === undefined ? "This session has no open chat." : `Goes to “${chat()!.title}”`}</p>
    </div>
  );
}

/** `last` puts it under the downloads. */
function AskCard(props: { ask: PageAsk; last: boolean; hold: Hold; browsing: Browsing }) {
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
    <div
      ref={(card) => props.hold(card, true)}
      class="popover page-note"
      role="group"
      aria-label="Question from the page"
      style={{ order: props.last ? 1 : undefined }}
    >
      <Icon name={says().icon} />
      <p class="page-note-text">
        <b>{shownOrigin(props.ask.site)}</b>{" "}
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

/** A card that goes by itself once it is `done`, unless the pointer or the keyboard is on it. */
function PassingCard(props: { done: boolean; hold: Hold; onHide(): void; children: JSX.Element }) {
  const [pointed, setPointed] = createSignal(false);
  const [focused, setFocused] = createSignal(false);
  createEffect(() => {
    if (!props.done || pointed() || focused()) return;
    const timer = setTimeout(() => props.onHide(), DONE_MS);
    onCleanup(() => clearTimeout(timer));
  });
  return (
    <div
      ref={(card) => props.hold(card)}
      class="popover page-note"
      onPointerEnter={() => setPointed(true)}
      onPointerLeave={() => setPointed(false)}
      onFocusIn={() => setFocused(true)}
      onFocusOut={() => setFocused(false)}
    >
      {props.children}
    </div>
  );
}

function CopiedCard(props: { copied: Copied; hold: Hold; browsing: Browsing }) {
  const shown = (count: number) => count.toLocaleString("en-US");
  const missed = () => (props.copied.missed === 0 ? "" : `${shown(props.copied.missed)} did not. `);
  return (
    <PassingCard done hold={props.hold} onHide={() => props.browsing.hideCopied()}>
      <Icon name="cookie" />
      <p class="page-note-text page-note-lines">
        <b>
          {shown(props.copied.came)} {props.copied.came === 1 ? "cookie" : "cookies"} came from Chrome
        </b>
        <span>{missed()}Reload a page to be signed in there.</span>
      </p>
      <IconButton
        icon="close"
        label="Close"
        onClick={() => {
          props.browsing.hideCopied();
          props.browsing.giveBack();
        }}
      />
    </PassingCard>
  );
}

function DownloadCard(props: { download: ListedDownload; hold: Hold; browsing: Browsing }) {
  const hide = () => props.browsing.downloads.hide(props.download.id);
  return (
    <PassingCard done={props.download.state === "done"} hold={props.hold} onHide={hide}>
      <DownloadRow download={props.download} browsing={props.browsing} />
      <IconButton
        icon="close"
        label={goesOn(props.download) ? "Hide" : "Close"}
        onClick={() => {
          hide();
          props.browsing.giveBack();
        }}
      />
    </PassingCard>
  );
}
