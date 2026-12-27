import { createEffect, createSignal, For, Match, onCleanup, onMount, Show, Switch } from "solid-js";
import { EmptyState } from "../flows/EmptyState";
import type { Attempt } from "../flows/Notice";
import { Button } from "../ui/Button";
import { Icon, type IconName } from "../ui/Icon";
import { AddressBox } from "./AddressBox";
import type { Browsing } from "./browsing";
import { Cards, WorkLogo } from "./Cards";
import type { ClaudePages } from "./claude";
import type { Homecoming } from "./home";
import { BookmarkList, DownloadList, HistoryList } from "./Lists";
import { NewPage } from "./NewPage";
import { Item, PageMenu } from "./PageMenu";
import type { Pages } from "./pages";
import { createPassPages } from "./passPages";
import { Popup } from "./Popup";
import type { Area, PageAction, PageSound, Rect } from "./shell";
import type { Device } from "./tools";
import { ToolsPanel } from "./tools/ToolsPanel";
import "./PageTab.css";

/** Room around a phone's page. */
const AROUND = 18;
const SCREEN_RADIUS = 14;
const LEAVE_FULL_MS = 3_000;
const DEVICES: { device?: Device; icon: IconName; label: string; note?: string }[] = [
  { icon: "desktop", label: "Fit" },
  { device: "phone", icon: "phone", label: "Phone", note: "390 × 844" },
  { device: "tablet", icon: "tablet", label: "Tablet", note: "820 × 1180" },
];

/** Puts the keyboard in the address of the page in front, with what stands there selected. */
export function editAddress(pages: Pages) {
  pages.leaveFull();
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
  homecoming?: Homecoming;
  /** A side panel is easing open or shut, and the area with it. */
  moving: boolean;
  attempt: Attempt;
}) {
  let box!: HTMLInputElement;
  let area!: HTMLDivElement;
  let menuAnchor!: HTMLDivElement;
  let sendAnchor!: HTMLDivElement;
  let sizeAnchor!: HTMLDivElement;
  const [phone, setPhone] = createSignal<Rect>();
  const page = () => props.pages.of(props.id);
  const url = () => page()?.url ?? "";
  const starred = () => props.browsing.records.bookmarks().some((bookmark) => bookmark.url === url());

  const act = (action: PageAction) => props.attempt("That did not reach the page.", () => props.pages.act(props.id, action));
  const setSound = (sound: PageSound) => void props.attempt("The sound of the page did not change.", () => props.pages.setSound(props.id, sound));
  const star = () =>
    props.attempt(starred() ? "The bookmark is still there." : "The page was not bookmarked.", () =>
      props.browsing.records.setBookmark(url(), page()?.title ?? "", !starred()),
    );
  const send = (what: "takePicture" | "pick" | "takeErrors") => {
    props.browsing.dismiss();
    void props.browsing.sending[what](props.id);
  };
  const resize = (change: () => Promise<void>) => {
    props.browsing.close();
    void props.attempt("The page kept its size.", change);
  };
  const popup = () => {
    const open = props.browsing.popup();
    return open === "site" ? undefined : open;
  };

  const tools = props.browsing.tools;
  const mine = tools.of(props.id);
  const errors = () => mine.console.errors().length;

  const measure = () => {
    const { x, y, width, height } = area.getBoundingClientRect();
    const screen = tools.screenOf(props.id);
    if (screen !== undefined && page() !== undefined) {
      const scale = Math.max(0.1, Math.min(1, (width - 2 * AROUND) / screen.width, (height - 2 * AROUND) / screen.height));
      // On whole pixels of the display, or the frame and the page would round apart.
      const whole = (length: number) => Math.round(length * devicePixelRatio) / devicePixelRatio;
      const [w, h] = [whole(screen.width * scale), whole(screen.height * scale)];
      const at = { x: whole(x + (width - w) / 2), y: whole(y + Math.max(AROUND, (height - h) / 2)), width: w, height: h };
      setPhone({ ...at, x: at.x - x, y: at.y - y });
      props.pages.setArea({ ...at, radius: SCREEN_RADIUS, screen: true });
      return;
    }
    setPhone();
    const radius = Number.parseFloat(getComputedStyle(area).borderBottomLeftRadius) || 0;
    const joined = mine.open() && tools.side() === "right" ? { joined: true as const } : {};
    props.pages.setArea({ x, y, width, height, radius, ...joined });
  };
  createEffect(() => {
    // The tools and the screen change where the page lies without a new size of the row.
    mine.open();
    tools.side();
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
        <WorkLogo work={props.claude.workIn(props.id)} browsing={props.browsing} />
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
        <div class="page-menu-anchor" ref={sendAnchor}>
          <button
            type="button"
            class="page-button"
            aria-label={errors() === 0 ? "Send to chat" : `Send to chat, ${errors()} console ${errors() === 1 ? "error" : "errors"}`}
            aria-haspopup="menu"
            aria-expanded={popup() === "send"}
            title="Send to chat"
            disabled={page() === undefined}
            onClick={() => (popup() === "send" ? props.browsing.close() : props.browsing.open("send"))}
          >
            <Icon name="send" />
            <Show when={errors() > 0}>
              <span class="page-count">{Math.min(errors(), 99)}</span>
            </Show>
          </button>
          <Show when={popup() === "send"}>
            <Popup label="Send to chat" menu anchor={() => sendAnchor} browsing={props.browsing}>
              <Item icon="picture" label="Picture of the page" onClick={() => send("takePicture")} />
              <Item icon="pick" label="Pick an element" onClick={() => send("pick")} />
              <Item
                icon="alert"
                label="Console errors"
                note={mine.level === "off" ? undefined : `${errors()}`}
                disabled={mine.level !== "off" && errors() === 0}
                onClick={() => send("takeErrors")}
              />
            </Popup>
          </Show>
        </div>
        <div class="page-menu-anchor" ref={sizeAnchor}>
          <button
            type="button"
            class="page-button"
            aria-label="Screen size"
            aria-haspopup="menu"
            aria-expanded={popup() === "size"}
            aria-pressed={mine.device() !== undefined}
            title="Screen size"
            disabled={page() === undefined}
            onClick={() => (popup() === "size" ? props.browsing.close() : props.browsing.open("size"))}
          >
            <Icon name={mine.device() === "tablet" ? "tablet" : "phone"} />
          </button>
          <Show when={popup() === "size"}>
            <Popup label="Screen size" menu anchor={() => sizeAnchor} browsing={props.browsing}>
              <For each={DEVICES}>
                {({ device, icon, label, note }) => (
                  <Item
                    icon={icon}
                    label={label}
                    note={note}
                    checked={mine.device() === device}
                    onClick={() => resize(() => tools.show(props.id, device))}
                  />
                )}
              </For>
              <Show when={mine.device() !== undefined}>
                <hr />
                <Item icon="turn" label="Turn" onClick={() => resize(() => tools.turn(props.id))} />
              </Show>
            </Popup>
          </Show>
        </div>
        <button
          type="button"
          class="page-button"
          aria-label="Developer tools"
          aria-keyshortcuts="F12"
          aria-pressed={mine.open()}
          title="Developer tools"
          disabled={page() === undefined}
          onClick={() => tools.toggle(props.id)}
        >
          <Icon name="code" />
        </button>
        <RowButton icon="fit" label="Full screen" keys="F11" disabled={!props.pages.canFill()} onClick={() => props.pages.toggleFull()} />
        <div class="page-menu-anchor" ref={menuAnchor}>
          <button
            type="button"
            class="page-button"
            aria-label="Browser menu"
            aria-haspopup="menu"
            aria-expanded={popup() !== undefined && popup() !== "send" && popup() !== "size"}
            title="Browser menu"
            onClick={() => (popup() === "menu" ? props.browsing.close() : props.browsing.open("menu"))}
          >
            <Icon name="more" />
          </button>
          <Switch>
            <Match when={popup() === "menu"}>
              <PageMenu id={props.id} pages={props.pages} browsing={props.browsing} anchor={() => menuAnchor} act={act} onSound={setSound} />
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
      <div class="page-work" data-side={tools.side()} data-tools={mine.open() ? "" : undefined}>
      <div class="page-area" ref={area}>
        <Show when={phone()}>
          {(at) => (
            <div
              class="page-screen"
              style={{ left: `${at().x}px`, top: `${at().y}px`, width: `${at().width}px`, height: `${at().height}px` }}
            />
          )}
        </Show>
        <Show when={props.pages.isFull()}>
          <LeaveFull pages={props.pages} />
        </Show>
        <Cards page={props.id} browsing={props.browsing} claude={props.claude} homecoming={props.homecoming} attempt={props.attempt} />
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
      <Show when={mine.open()}>
        <ToolsPanel page={props.id} tools={tools} onEdge={() => act("devtools")} onReload={() => act("reload")} />
      </Show>
      </div>
    </section>
  );
}

/** The way out of full screen for the pointer: it shows for a moment, and again at the window's top edge. */
function LeaveFull(props: { pages: Pages }) {
  const [isShown, setShown] = createSignal(true);
  const passPages = createPassPages();
  let timer: ReturnType<typeof setTimeout> | undefined;
  const hideIn = (ms: number) => {
    clearTimeout(timer);
    // Over a page in a window of its own the edge would not feel the pointer, so there it stays.
    timer = setTimeout(() => setShown(!props.pages.isInDocument()), ms);
  };
  hideIn(LEAVE_FULL_MS);
  onCleanup(() => clearTimeout(timer));
  return (
    <div
      class="page-full"
      onPointerEnter={() => {
        clearTimeout(timer);
        passPages(true);
        setShown(true);
      }}
      onPointerLeave={() => {
        passPages(false);
        hideIn(300);
      }}
    >
      <button
        type="button"
        class="popover"
        classList={{ "is-shown": isShown() }}
        tabindex="-1"
        aria-keyshortcuts="F11"
        onClick={() => props.pages.toggleFull()}
      >
        Exit full screen <kbd aria-hidden="true">F11</kbd>
      </button>
    </div>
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
            "border-radius": cornersOf(picture().at),
          }}
        />
      )}
    </Show>
  );
}

function cornersOf({ radius, joined, screen }: Area): string {
  return screen ? `${radius}px` : `0 0 ${joined ? 0 : radius}px ${radius}px`;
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
