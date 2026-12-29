import { type JSX, Show } from "solid-js";
import { Icon } from "../ui/Icon";
import type { Browsing } from "./browsing";
import { isLocal, plain, shownAddress, shownSite, shownTitle, siteOf } from "./site";
import "./Entry.css";

/** How much of the end always shows. */
const TAIL = 14;
/** Less than this is no shorter as "…". */
const LEAST_CUT = 3;

/** Text whose end always shows; its start gives way where it does not fit. */
function Cut(props: { text: string; tail: number; host?: boolean }) {
  const letters = () => [...props.text];
  return (
    <span class="cut" classList={{ "cut-host": props.host }}>
      <span class="cut-head" data-truncate>
        {letters().slice(0, -props.tail).join("")}
      </span>
      <span class="cut-tail">{letters().slice(-props.tail).join("")}</span>
    </span>
  );
}

/** A file's name or path, whose end says what type it is. */
export const Middle = (props: { text: string }) => <Cut text={props.text} tail={TAIL} />;

/**
 * A host, whose end says whose it is: cut only before a dot, as half of a name can read as another,
 * and never in its last two names.
 */
export function Host(props: { text: string }) {
  const tail = () => {
    const letters = [...props.text];
    const dot = Math.min(letters.lastIndexOf(".", -TAIL), letters.lastIndexOf(".", letters.lastIndexOf(".") - 1));
    return dot >= LEAST_CUT ? letters.length - dot : letters.length;
  };
  return <Cut text={props.text} tail={tail()} host />;
}

type Page = { url: string; title: string };
const untitled = (page: Page) => plain(page.title).trim() === "";

/** A page's address, whose path gives way before its host. The host is left out where the title is only that. */
export function Address(props: { page: Page }) {
  const shown = () => shownAddress(props.page.url);
  const host = () => shown().split(/[/?#]/, 1)[0]!;
  return (
    <span class="entry-address">
      <Show when={!props.page.url.startsWith("file:")} fallback={<Middle text={shown()} />}>
        <Show when={!untitled(props.page)}>
          <Host text={host()} />
        </Show>
        <span class="address-path one-line" data-truncate>
          {shown().slice(host().length)}
        </span>
      </Show>
    </span>
  );
}

/** What a page calls itself, or the name of its file or site when it does not say. */
export function Title(props: { page: Page }) {
  const text = () => shownTitle(props.page);
  return (
    <span class="entry-title one-line" data-truncate>
      <Show when={untitled(props.page)} fallback={text()}>
        <Show when={props.page.url.startsWith("file:")} fallback={<Host text={text()} />}>
          <Middle text={text()} />
        </Show>
      </Show>
    </span>
  );
}

/** The site's icon, or a letter for it until one is known: its page's for a server on this PC, else its own. */
export function SiteIcon(props: { page: Page; browsing: Browsing }) {
  const site = () => siteOf(props.page.url);
  const letter = (at: string) =>
    (isLocal(at) ? shownTitle(props.page) : (new URL(at).hostname.split(".").at(-2) ?? shownSite(at))).charAt(0).toUpperCase();
  const icon = () => {
    const at = site();
    return at === undefined ? undefined : props.browsing.pictures.icons.of(at);
  };
  return (
    <span class="site-icon" aria-hidden="true">
      <Show
        when={icon()}
        fallback={
          <Show when={site()} fallback={<Icon name="file" />}>
            {(at) => <span class="site-letter">{letter(at())}</span>}
          </Show>
        }
      >
        {(src) => <img src={src()} alt="" />}
      </Show>
    </span>
  );
}

/** One page of a list: its icon, title and address, and what stands at the end of the row. */
export function Entry(props: {
  page: Page;
  browsing: Browsing;
  when?: string;
  /** Takes the page out of the list, under this name. */
  remove?: { label: string; run(): void };
  onPick(): void;
}) {
  const title = () => shownTitle(props.page);
  return (
    <div class="entry" classList={{ "entry-removable": props.remove !== undefined }}>
      <button
        type="button"
        class="entry-page in-row"
        title={shownAddress(props.page.url)}
        onClick={() => props.onPick()}
      >
        <SiteIcon page={props.page} browsing={props.browsing} />
        <Title page={props.page} />
        <Address page={props.page} />
        <Show when={props.when}>
          <time class="entry-when">{props.when}</time>
        </Show>
      </button>
      <Show when={props.remove}>
        {(remove) => (
          <button
            type="button"
            class="entry-remove round"
            aria-label={`${remove().label}: ${title()}`}
            title={remove().label}
            onClick={() => remove().run()}
          >
            <Icon name="close" small />
          </button>
        )}
      </Show>
    </div>
  );
}

export function Section(props: { title: string; empty: string; none: boolean; children: JSX.Element }) {
  return (
    <section aria-label={props.title}>
      <h2 class="entry-section caps">{props.title}</h2>
      <Show when={!props.none} fallback={<p class="entry-none">{props.empty}</p>}>
        {props.children}
      </Show>
    </section>
  );
}
