import { type JSX, Show } from "solid-js";
import { Icon } from "../ui/Icon";
import type { Browsing } from "./browsing";
import { isLocal, shownAddress, shownSite, shownTitle, siteOf } from "./site";
import "./Entry.css";

/** How much of the end always shows. */
const TAIL = 14;
const MOST_TAIL = 32;

/**
 * Text from outside, cut in its middle when it does not fit: its end says what type a file is, and
 * whose a host is. Of a `host` no name between dots is cut in two, as half of one can read as another.
 */
export function Middle(props: { text: string; host?: boolean }) {
  const letters = () => [...props.text];
  const tail = () => {
    const dot = props.host ? letters().lastIndexOf(".", -TAIL) : -1;
    return dot < 0 ? TAIL : Math.min(letters().length - dot, MOST_TAIL);
  };
  return (
    <span class="middle" title={props.text}>
      <span class="middle-head" data-truncate>
        {letters().slice(0, -tail()).join("")}
      </span>
      <span class="middle-tail" data-truncate>
        {letters().slice(-tail()).join("")}
      </span>
    </span>
  );
}

/** The site's icon, or a letter for it until one is known: its page's for a server on this PC, else its own. */
export function SiteIcon(props: { page: { url: string; title: string }; browsing: Browsing }) {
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
  page: { url: string; title: string };
  browsing: Browsing;
  when?: string;
  /** Takes the page out of the list, under this name. */
  remove?: { label: string; run(): void };
  onPick(): void;
}) {
  const title = () => shownTitle(props.page);
  return (
    <div class="entry" classList={{ "entry-removable": props.remove !== undefined }}>
      <button type="button" class="entry-page" title={shownAddress(props.page.url)} onClick={() => props.onPick()}>
        <SiteIcon page={props.page} browsing={props.browsing} />
        <span class="entry-title" data-truncate>
          {title()}
        </span>
        <span class="entry-address" data-truncate>
          {shownAddress(props.page.url)}
        </span>
        <Show when={props.when}>
          <time class="entry-when">{props.when}</time>
        </Show>
      </button>
      <Show when={props.remove}>
        {(remove) => (
          <button
            type="button"
            class="entry-remove"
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
      <h2 class="entry-section">{props.title}</h2>
      <Show when={!props.none} fallback={<p class="entry-none">{props.empty}</p>}>
        {props.children}
      </Show>
    </section>
  );
}
