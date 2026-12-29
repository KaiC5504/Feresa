import { createEffect, createSignal, For, type JSX, on, onMount, Show } from "solid-js";
import type { PageVisit } from "../protocol/PageVisit";
import { Button } from "../ui/Button";
import type { Browsing } from "./browsing";
import { DownloadRow } from "./DownloadRow";
import { goesOn } from "./downloads";
import { Entry } from "./Entry";
import { Popup } from "./Popup";
import { SearchBox } from "./SearchBox";
import { fileName, shownAddress, shownTitle, shownWhen } from "./site";

const HISTORY_STEP = 50;
/** How near its end, in pixels, a list asks for more. */
const NEAR_END = 200;

/** The row that had the keyboard is gone. */
const focusSearch = () => document.querySelector<HTMLElement>(".page-pop .page-search > input")?.focus();

type ListProps = { browsing: Browsing; anchor(): HTMLElement };

/** The card of one list: its name, a search, and the entries, which scroll. */
function ListCard(
  props: ListProps & {
    title: string;
    clear?: boolean;
    query: string;
    onQuery(query: string): void;
    onNearEnd?(): void;
    isEmpty: boolean;
    /** Shown when there are no entries, and when none is found. */
    empty: string;
    noMatch: string;
    children: JSX.Element;
  },
) {
  const search = () => `Search ${props.title.toLowerCase()}`;
  return (
    <Popup label={props.title} class="page-pop-wide" anchor={props.anchor} browsing={props.browsing}>
      <div class="page-pop-head in-row">
        <h2 class="page-pop-title">{props.title}</h2>
        <Show when={props.clear}>
          <Button size="sm" onClick={() => props.browsing.ask({ kind: "forget" })}>
            Clear
          </Button>
        </Show>
      </div>
      <SearchBox label={search()} placeholder={search()} value={props.query} onInput={props.onQuery} />
      <div
        class="page-pop-list"
        onScroll={({ currentTarget: list }) => {
          if (list.scrollHeight - list.scrollTop - list.clientHeight < NEAR_END) props.onNearEnd?.();
        }}
      >
        {props.children}
        <Show when={props.isEmpty}>
          <p class="entry-none">{props.query.trim() === "" ? props.empty : props.noMatch}</p>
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
      isEmpty={visits()?.length === 0}
      empty="Pages you open show here."
      noMatch="No page matches."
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
      isEmpty={shown().length === 0}
      empty="The star beside the address keeps a page here."
      noMatch="No bookmark matches."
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
      isEmpty={loaded() && shown().length === 0}
      empty="Files you download show here."
      noMatch="No download matches."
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
