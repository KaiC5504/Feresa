import { createEffect, createSignal, For, type JSX, on, onMount, Show } from "solid-js";
import type { PageVisit } from "../protocol/PageVisit";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";
import type { Browsing } from "./browsing";
import { DownloadRow } from "./DownloadRow";
import { goesOn } from "./downloads";
import { Entry } from "./Entry";
import { Popup } from "./Popup";
import { fileName, shownAddress, shownTitle, shownWhen } from "./site";

const HISTORY_STEP = 50;
/** How near its end, in pixels, a list asks for more. */
const NEAR_END = 200;

/** The row that had the keyboard is gone. */
const focusSearch = () => document.querySelector<HTMLElement>(".page-pop .page-search > input")?.focus();

type ListProps = { browsing: Browsing; anchor(): HTMLElement };

const none = (query: string, empty: string, noMatch: string) => (query.trim() === "" ? empty : noMatch);

/** The card of one list: its name, a search, and the entries, which scroll. */
function ListCard(
  props: ListProps & {
    title: string;
    clear?: boolean;
    query: string;
    onQuery(query: string): void;
    onNearEnd?(): void;
    /** Shown when there are no entries. */
    none?: string;
    children: JSX.Element;
  },
) {
  const search = () => `Search ${props.title.toLowerCase()}`;
  return (
    <Popup label={props.title} class="page-pop-wide" anchor={props.anchor} browsing={props.browsing}>
      <div class="page-pop-head">
        <h2 class="page-pop-title">{props.title}</h2>
        <Show when={props.clear}>
          <Button size="sm" onClick={() => props.browsing.ask({ kind: "forget" })}>
            Clear
          </Button>
        </Show>
      </div>
      <label class="page-search">
        <Icon name="find" />
        <input
          type="text"
          aria-label={search()}
          placeholder={search()}
          autocomplete="off"
          spellcheck={false}
          value={props.query}
          onInput={(event) => props.onQuery(event.currentTarget.value)}
        />
      </label>
      <div
        class="page-pop-list"
        onScroll={({ currentTarget: list }) => {
          if (list.scrollHeight - list.scrollTop - list.clientHeight < NEAR_END) props.onNearEnd?.();
        }}
      >
        {props.children}
        <Show when={props.none}>
          <p class="entry-none">{props.none}</p>
        </Show>
      </div>
    </Popup>
  );
}

export function HistoryList(props: ListProps) {
  const [query, setQuery] = createSignal("");
  const [visits, setVisits] = createSignal<PageVisit[]>();
  let asked = 0;
  let more = false;

  async function load(before?: PageVisit) {
    const mine = ++asked;
    more = false;
    const found = await props.browsing.records.history(HISTORY_STEP, query().trim(), before?.visited_ms);
    if (mine !== asked) return;
    more = found.length === HISTORY_STEP;
    setVisits((shown) => (before === undefined ? found : [...(shown ?? []), ...found]));
  }
  createEffect(on(query, () => void load()));

  const forget = (url: string) =>
    props.browsing.attempt("The page is still in the history.", async () => {
      await props.browsing.forgetPage(url);
      setVisits((shown) => shown?.filter((visit) => visit.url !== url));
      focusSearch();
    });

  return (
    <ListCard
      {...props}
      title="History"
      clear
      query={query()}
      onQuery={setQuery}
      onNearEnd={() => more && void load(visits()?.at(-1))}
      none={visits()?.length === 0 ? none(query(), "Pages you open show here.", "No page matches.") : undefined}
    >
      <For each={visits()}>
        {(visit) => (
          <Entry
            page={visit}
            browsing={props.browsing}
            when={shownWhen(visit.visited_ms)}
            remove={{ label: "Remove from history", run: () => void forget(visit.url) }}
            onPick={() => void props.browsing.go(visit.url)}
          />
        )}
      </For>
    </ListCard>
  );
}

export function BookmarkList(props: ListProps) {
  const [query, setQuery] = createSignal("");
  const shown = () => {
    const wanted = query().trim().toLowerCase();
    return [...props.browsing.records.bookmarks()]
      .reverse()
      .filter((page) => `${shownTitle(page)}\n${shownAddress(page.url)}`.toLowerCase().includes(wanted));
  };
  const remove = (url: string, title: string) =>
    props.browsing.attempt("The bookmark is still there.", async () => {
      await props.browsing.records.setBookmark(url, title, false);
      focusSearch();
    });

  return (
    <ListCard
      {...props}
      title="Bookmarks"
      query={query()}
      onQuery={setQuery}
      none={
        shown().length > 0
          ? undefined
          : none(query(), "The star beside the address keeps a page here.", "No bookmark matches.")
      }
    >
      <For each={shown()}>
        {(page) => (
          <Entry
            page={page}
            browsing={props.browsing}
            remove={{ label: "Remove bookmark", run: () => void remove(page.url, page.title) }}
            onPick={() => void props.browsing.go(page.url)}
          />
        )}
      </For>
    </ListCard>
  );
}

export function DownloadList(props: ListProps) {
  const [query, setQuery] = createSignal("");
  const downloads = () => props.browsing.downloads;
  // By id, so a row keeps its element and its focus while its progress moves.
  const shown = () => {
    const wanted = query().trim().toLowerCase();
    return downloads()
      .list()
      .filter((download) => fileName(download.path).toLowerCase().includes(wanted))
      .map((download) => download.id);
  };
  const when = (started_ms?: number) => (started_ms === undefined ? undefined : shownWhen(started_ms));
  const [loaded, setLoaded] = createSignal(false);
  onMount(() => void downloads().load().then(() => setLoaded(true)));

  return (
    <ListCard
      {...props}
      title="Downloads"
      clear={downloads().list().some((download) => !goesOn(download))}
      query={query()}
      onQuery={setQuery}
      none={!loaded() || shown().length > 0 ? undefined : none(query(), "Files you download show here.", "No download matches.")}
    >
      <For each={shown()}>
        {(id) => (
          <Show when={downloads().list().find((download) => download.id === id)}>
            {(download) => (
              <DownloadRow download={download()} browsing={props.browsing} when={when(download().started_ms)} />
            )}
          </Show>
        )}
      </For>
    </ListCard>
  );
}
