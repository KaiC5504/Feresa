import { batch, createSignal, For, Show } from "solid-js";
import type { PageSuggestion } from "../protocol/PageSuggestion";
import { Icon } from "../ui/Icon";
import type { Browsing } from "./browsing";
import { Address, SiteIcon, Title } from "./Entry";
import type { Pages } from "./pages";
import { SitePermissions } from "./SitePermissions";
import { siteOf } from "./site";
import "./basics.css";
import "./AddressBox.css";

const MOST_SUGGESTED = 6;
const LIST_ID = "page-suggestions";

/** The page's address, with its site's permissions at the start and suggestions under what is typed. */
export function AddressBox(props: {
  id: string;
  pages: Pages;
  browsing: Browsing;
  ref(box: HTMLInputElement): void;
}) {
  let box!: HTMLInputElement;
  let anchor!: HTMLDivElement;
  const [suggested, setSuggested] = createSignal<PageSuggestion[]>([]);
  const [active, setActive] = createSignal(-1);
  let asked = 0;
  const url = () => props.pages.of(props.id)?.url ?? "";
  const site = () => siteOf(url());

  function endSuggestions() {
    asked++;
    setActive(-1);
    setSuggested([]);
  }

  async function onInput() {
    props.pages.setTyped(props.id, box.value);
    setActive(-1);
    const query = box.value.trim();
    if (query === "") return endSuggestions();
    const mine = ++asked;
    const found = await props.browsing.records.suggest(query, MOST_SUGGESTED);
    if (mine !== asked) return;
    batch(() => {
      setActive(-1);
      setSuggested(found);
    });
  }

  function go(address: string) {
    if (address === "") return;
    endSuggestions();
    box.blur();
    void props.browsing.go(address);
  }

  function onKeyDown(event: KeyboardEvent) {
    if (event.isComposing) return;
    const all = suggested();
    if (event.key === "Escape") {
      endSuggestions();
      props.pages.setTyped(props.id);
      box.select();
    } else if (all.length > 0 && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
      // One place more than there are suggestions: none, which is the typed text.
      const places = all.length + 1;
      setActive((at) => ((at + 1 + (event.key === "ArrowDown" ? 1 : -1) + places) % places) - 1);
      event.preventDefault();
    }
  }

  // A click into the address selects all of it, but one more places the caret.
  let clickedIn = false;

  return (
    <form
      class="page-address-form in-row"
      onSubmit={(event) => {
        event.preventDefault();
        go(suggested()[active()]?.url ?? box.value.trim());
      }}
    >
      <Show when={url() !== ""}>
        <div class="page-site-anchor" ref={anchor}>
          <button
            type="button"
            class="page-site round"
            aria-label="Site permissions"
            aria-expanded={props.browsing.popup() === "site"}
            title={site() === undefined ? undefined : "Site permissions"}
            disabled={site() === undefined}
            onClick={() => (props.browsing.popup() === "site" ? props.browsing.close() : props.browsing.open("site"))}
          >
            <Show when={props.pages.of(props.id)?.icon} fallback={<Icon name={site() === undefined ? "file" : "globe"} />}>
              {(icon) => <img src={icon()} alt="" />}
            </Show>
          </button>
          <Show when={props.browsing.popup() === "site" && site()} keyed>
            {(at) => <SitePermissions page={props.id} site={at} browsing={props.browsing} anchor={() => anchor} />}
          </Show>
        </div>
      </Show>
      <input
        ref={(el) => {
          box = el;
          props.ref(el);
        }}
        class="page-address bare-input"
        type="text"
        role="combobox"
        aria-label="Address"
        aria-keyshortcuts="Control+L"
        aria-autocomplete="list"
        aria-expanded={suggested().length > 0}
        aria-controls={suggested().length > 0 ? LIST_ID : undefined}
        aria-activedescendant={active() < 0 ? undefined : `${LIST_ID}-${active()}`}
        placeholder="Search or type an address"
        autocomplete="off"
        spellcheck={false}
        value={props.pages.typed(props.id) ?? url()}
        onInput={() => void onInput()}
        onFocus={() => {
          props.pages.focused();
          props.browsing.dismiss();
        }}
        onBlur={endSuggestions}
        onPointerDown={() => (clickedIn = document.activeElement !== box)}
        onClick={() => {
          if (clickedIn && box.selectionStart === box.selectionEnd) box.select();
        }}
        onKeyDown={onKeyDown}
      />
      <Show when={suggested().length > 0}>
        {/* A press on it must not take the focus from the address, which would close it before the click. */}
        <div
          class="page-suggestions"
          id={LIST_ID}
          role="listbox"
          aria-label="Suggestions"
          onMouseDown={(event) => event.preventDefault()}
        >
          <For each={suggested()}>
            {(page, at) => (
              <div
                class="page-suggestion in-row"
                id={`${LIST_ID}-${at()}`}
                role="option"
                aria-selected={at() === active()}
                onClick={() => go(page.url)}
              >
                <SiteIcon page={page} browsing={props.browsing} />
                <Title page={page} />
                <Address page={page} />
                <Show when={page.bookmarked}>
                  <Icon name="star" />
                </Show>
              </div>
            )}
          </For>
        </div>
      </Show>
    </form>
  );
}
