import { createEffect, Match, onCleanup, onMount, Show, Switch } from "solid-js";
import { EmptyState } from "../flows/EmptyState";
import type { Attempt } from "../flows/Notice";
import { Button } from "../ui/Button";
import { Icon, type IconName } from "../ui/Icon";
import { AddressBox } from "./AddressBox";
import type { Browsing } from "./browsing";
import { Cards } from "./Cards";
import type { ClaudePages } from "./claude";
import { BookmarkList, DownloadList, HistoryList } from "./Lists";
import { NewPage } from "./NewPage";
import { PageMenu } from "./PageMenu";
import type { Pages } from "./pages";
import type { PageAction } from "./shell";
import "./PageTab.css";

/** Puts the keyboard in the address of the page in front, with what stands there selected. */
export function editAddress(pages: Pages) {
  pages.takeKeyboard();
  const box = document.querySelector<HTMLInputElement>(".page-address");
  box?.focus();
  box?.select();
}

/** One page's tab: its address row, and the area the shell lays the page over. */
export function PageTab(props: {
  id: string;
  pages: Pages;
  browsing: Browsing;
  claude: ClaudePages;
  /** A side panel is easing open or shut, and the area with it. */
  moving: boolean;
  attempt: Attempt;
}) {
  let box!: HTMLInputElement;
  let area!: HTMLDivElement;
  let menuAnchor!: HTMLDivElement;
  const page = () => props.pages.of(props.id);
  const url = () => page()?.url ?? "";
  const starred = () => props.browsing.records.bookmarks().some((bookmark) => bookmark.url === url());

  const act = (action: PageAction) => props.attempt("That did not reach the page.", () => props.pages.act(props.id, action));
  const star = () =>
    props.attempt(starred() ? "The bookmark is still there." : "The page was not bookmarked.", () =>
      props.browsing.records.setBookmark(url(), page()?.title ?? "", !starred()),
    );
  const popup = () => {
    const open = props.browsing.popup();
    return open === "site" ? undefined : open;
  };

  const measure = () => {
    const { x, y, width, height } = area.getBoundingClientRect();
    const radius = Number.parseFloat(getComputedStyle(area).borderBottomLeftRadius) || 0;
    props.pages.setArea({ x, y, width, height, radius });
  };
  createEffect(() => {
    measure();
    if (!props.moving) return;
    let frame = requestAnimationFrame(function follow() {
      measure();
      frame = requestAnimationFrame(follow);
    });
    onCleanup(() => cancelAnimationFrame(frame));
  });
  onMount(() => {
    const observer = new ResizeObserver(measure);
    observer.observe(area);
    onCleanup(() => {
      observer.disconnect();
      props.pages.setArea(undefined);
    });
    if (page() === undefined && (box.value === "" || props.pages.typed(props.id) !== undefined)) box.focus();
    void props.browsing.records.loadBookmarks();
  });

  return (
    <section class="page-tab" aria-label="Browser page">
      <div class="page-row">
        <RowButton icon="back" label="Back" keys="Alt+ArrowLeft" disabled={!page()?.can_go_back} onClick={() => act("back")} />
        <RowButton
          icon="forward"
          label="Forward"
          keys="Alt+ArrowRight"
          disabled={!page()?.can_go_forward}
          onClick={() => act("forward")}
        />
        <RowButton
          icon={page()?.loading ? "close" : "reload"}
          label={page()?.loading ? "Stop" : "Reload"}
          keys={page()?.loading ? undefined : "F5"}
          disabled={page() === undefined}
          onClick={() => act(page()?.loading ? "stop" : "reload")}
        />
        <AddressBox id={props.id} pages={props.pages} browsing={props.browsing} ref={(el) => (box = el)} />
        <button
          type="button"
          class="page-button page-star"
          aria-label="Bookmark"
          aria-pressed={starred()}
          title={starred() ? "Remove bookmark" : "Bookmark"}
          disabled={url() === ""}
          onClick={() => void star()}
        >
          <Icon name="star" />
        </button>
        <div class="page-menu-anchor" ref={menuAnchor}>
          <button
            type="button"
            class="page-button"
            aria-label="Browser menu"
            aria-haspopup="menu"
            aria-expanded={popup() !== undefined}
            title="Browser menu"
            onClick={() => (popup() === "menu" ? props.browsing.close() : props.browsing.open("menu"))}
          >
            <Icon name="more" />
          </button>
          <Switch>
            <Match when={popup() === "menu"}>
              <PageMenu id={props.id} pages={props.pages} browsing={props.browsing} anchor={() => menuAnchor} act={act} />
            </Match>
            <Match when={popup() === "history"}>
              <HistoryList browsing={props.browsing} anchor={() => menuAnchor} />
            </Match>
            <Match when={popup() === "bookmarks"}>
              <BookmarkList browsing={props.browsing} anchor={() => menuAnchor} />
            </Match>
            <Match when={popup() === "downloads"}>
              <DownloadList browsing={props.browsing} anchor={() => menuAnchor} />
            </Match>
          </Switch>
        </div>
      </div>
      <div class="page-area" ref={area}>
        <Cards page={props.id} browsing={props.browsing} claude={props.claude} />
        <Switch>
          <Match when={props.pages.problem(props.id)}>
            {(problem) => (
              <EmptyState title="This page could not be opened" text={problem()}>
                <ReloadPage onClick={() => act("reload")} />
              </EmptyState>
            )}
          </Match>
          <Match when={page()?.gone}>
            <EmptyState title="This page stopped working" text="Reload opens it again at its address.">
              <ReloadPage onClick={() => act("reload")} />
            </EmptyState>
          </Match>
          <Match when={props.pages.isNew(props.id)}>
            <NewPage browsing={props.browsing} />
          </Match>
        </Switch>
      </div>
    </section>
  );
}

/** The page in front as it last looked, exactly where it was, for a dialog to dim. */
export function PagePicture(props: { pages: Pages }) {
  return (
    <Show when={props.pages.picture()}>
      {(picture) => (
        <img
          class="page-still"
          src={picture().src}
          alt=""
          decoding="sync"
          elementtiming="page-still"
          style={{
            left: `${picture().at.x}px`,
            top: `${picture().at.y}px`,
            width: `${picture().at.width}px`,
            height: `${picture().at.height}px`,
            "border-radius": `0 0 ${picture().at.radius}px ${picture().at.radius}px`,
          }}
        />
      )}
    </Show>
  );
}

function ReloadPage(props: { onClick(): void }) {
  return (
    <Button kind="primary" onClick={() => props.onClick()}>
      Reload
    </Button>
  );
}

function RowButton(props: { icon: IconName; label: string; keys?: string; disabled?: boolean; onClick(): void }) {
  return (
    <button
      type="button"
      class="page-button"
      aria-label={props.label}
      aria-keyshortcuts={props.keys}
      title={props.label}
      disabled={props.disabled}
      onClick={() => props.onClick()}
    >
      <Icon name={props.icon} />
    </button>
  );
}
