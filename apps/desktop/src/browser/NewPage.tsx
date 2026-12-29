import { createResource, For, Show } from "solid-js";
import type { PageVisit } from "../protocol/PageVisit";
import type { Browsing } from "./browsing";
import { Entry, Section, SiteIcon, Title } from "./Entry";
import { isLocal, pageOf, shownAddress, shownWhen, siteOf } from "./site";
import "./PictureCard.css";
import "./NewPage.css";

/** How far back it looks for the owner's own pages among everything else they opened. */
const LOOKED_AT = 500;
const MOST_LOCAL = 3;
const MOST_LISTED = 8;

function firstOfEach(visits: PageVisit[], key: (visit: PageVisit) => string | undefined, most: number): PageVisit[] {
  const seen = new Map<string | undefined, PageVisit>();
  for (const visit of visits) if (!seen.has(key(visit))) seen.set(key(visit), visit);
  return [...seen.values()].slice(0, most);
}

/** What a page tab shows before it has an address: the owner's own pages, then their bookmarks and recent sites. */
export function NewPage(props: { browsing: Browsing }) {
  const [history] = createResource(props.browsing.forgotten, () => props.browsing.records.history(LOOKED_AT));
  const visits = () => history.latest ?? [];
  const local = () => firstOfEach(visits().filter((v) => isLocal(v.url)), (v) => pageOf(v.url), MOST_LOCAL);
  const sites = () => firstOfEach(visits().filter((v) => !isLocal(v.url)), (v) => siteOf(v.url), MOST_LISTED);
  const bookmarks = () => [...props.browsing.records.bookmarks()].reverse().slice(0, MOST_LISTED);
  const go = (url: string) => void props.browsing.go(url);

  return (
    <div class="new-page">
      {/* Nothing until the history is in, so the lists do not jump down when the pictures come above them. */}
      <Show when={history.latest}>
        <div class="new-page-column">
          <Show when={local().length > 0}>
            <section aria-label="On this PC">
              <h2 class="entry-section caps">On this PC</h2>
              <div class="picture-cards">
                <For each={local()}>
                  {(page) => (
                    <button type="button" class="picture-card in-stack" title={shownAddress(page.url)} onClick={() => go(page.url)}>
                      <span class="page-card-picture">
                        <Show
                          when={props.browsing.pictures.stills.of(pageOf(page.url))}
                          fallback={<SiteIcon page={page} browsing={props.browsing} />}
                        >
                          {(still) => <img src={still()} alt="" />}
                        </Show>
                      </span>
                      <span class="page-card-name in-row">
                        <SiteIcon page={page} browsing={props.browsing} />
                        <Title page={page} />
                      </span>
                    </button>
                  )}
                </For>
              </div>
            </section>
          </Show>
          <div class="new-page-lists">
            <Section title="Bookmarks" none={bookmarks().length === 0} empty="The star beside the address keeps a page here.">
              <For each={bookmarks()}>
                {(page) => <Entry page={page} browsing={props.browsing} onPick={() => go(page.url)} />}
              </For>
            </Section>
            <Section title="Recent sites" none={sites().length === 0} empty="Sites you open show here.">
              <For each={sites()}>
                {(page) => (
                  <Entry page={page} browsing={props.browsing} when={shownWhen(page.visited_ms)} onPick={() => go(page.url)} />
                )}
              </For>
            </Section>
          </div>
        </div>
      </Show>
    </div>
  );
}
