import { createSignal, For, type JSX, onCleanup, onMount, Show } from "solid-js";
import { EmptyState } from "../flows/EmptyState";
import type { Attempt } from "../flows/Notice";
import { Button } from "../ui/Button";
import { Icon, type IconName } from "../ui/Icon";
import { unzoomed } from "../ui/pixelRatio";
import { AddressBox } from "./AddressBox";
import type { Browsing, Popup as Popups } from "./browsing";
import { Cards, WorkLogo } from "./Cards";
import type { ClaudePages } from "./claude";
import type { Homecoming } from "./home";
import { IconButton, type IconButtonProps } from "./IconButton";
import { keepMeasured } from "./keepMeasured";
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
/** Windows keeps the first 5 pixels of a window that is not maximised for resizing it. */
const LEAVE_FULL_EDGE = 13;
const DEVICES: { device?: Device; icon: IconName; label: string; note?: string }[] = [
  { icon: "desktop", label: "Fit" },
  { device: "phone", icon: "phone", label: "Phone", note: "390 × 844" },
  { device: "tablet", icon: "tablet", label: "Tablet", note: "820 × 1180" },
];
const LISTS: Partial<Record<Popups, typeof HistoryList>> = {
  history: HistoryList,
  bookmarks: BookmarkList,
  downloads: DownloadList,
};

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

  const tools = props.browsing.tools;
  const mine = tools.of(props.id);
  const errors = () => mine.console.errors().length;

  keepMeasured(() => area, () => props.moving, () => {
    // The tools and the screen change where the page lies without a new size of the row.
    const [isOpen, side] = [mine.open(), tools.side()];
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
    const joined = isOpen && side === "right" ? { joined: true as const } : {};
    props.pages.setArea({ x, y, width, height, radius, ...joined });
  });
  onMount(() => {
    onCleanup(() => props.pages.setArea(undefined));
    if (page() === undefined && (box.value === "" || props.pages.typed(props.id) !== undefined)) box.focus();
    void props.browsing.records.loadBookmarks();
  });

  const broken = () => {
    const problem = props.pages.problem(props.id);
    if (problem) return { title: "This page could not be opened", text: problem };
    return page()?.gone && { title: "This page stopped working", text: "Reload opens it again at its address." };
  };

  return (
    <section class="page-tab fills" aria-label="Browser page">
      <div class="page-row in-row">
        <IconButton icon="back" label="Back" keys="Alt+ArrowLeft" disabled={!page()?.can_go_back} onClick={() => act("back")} />
        <IconButton
          icon="forward"
          label="Forward"
          keys="Alt+ArrowRight"
          disabled={!page()?.can_go_forward}
          onClick={() => act("forward")}
        />
        <IconButton
          icon={page()?.loading ? "close" : "reload"}
          label={page()?.loading ? "Stop" : "Reload"}
          keys={page()?.loading ? undefined : "F5"}
          disabled={page() === undefined}
          onClick={() => act(page()?.loading ? "stop" : "reload")}
        />
        <AddressBox id={props.id} pages={props.pages} browsing={props.browsing} ref={(el) => (box = el)} />
        <Show when={mine.afar()}>
          <span class="page-afar" role="status">
            <Icon name="phone" />
            On your iPhone
          </span>
        </Show>
        <WorkLogo work={props.claude.workIn(props.id)} browsing={props.browsing} />
        <IconButton
          class="page-star"
          icon="star"
          label="Bookmark"
          title={starred() ? "Remove bookmark" : "Bookmark"}
          pressed={starred()}
          disabled={url() === ""}
          onClick={() => void star()}
        />
        <Opener
          icon="send"
          label={errors() === 0 ? "Send to chat" : `Send to chat, ${errors()} console ${errors() === 1 ? "error" : "errors"}`}
          title="Send to chat"
          count={errors()}
          disabled={page() === undefined}
          opens={["send"]}
          browsing={props.browsing}
        >
          {(anchor) => (
            <Popup label="Send to chat" menu anchor={anchor} browsing={props.browsing}>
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
          )}
        </Opener>
        <Opener
          icon={mine.how.device === "tablet" ? "tablet" : "phone"}
          label="Screen size"
          pressed={mine.how.device !== undefined}
          disabled={page() === undefined}
          opens={["size"]}
          browsing={props.browsing}
        >
          {(anchor) => (
            <Popup label="Screen size" menu anchor={anchor} browsing={props.browsing}>
              <For each={DEVICES}>
                {({ device, icon, label, note }) => (
                  <Item
                    icon={icon}
                    label={label}
                    note={note}
                    checked={mine.how.device === device}
                    onClick={() => resize(() => tools.show(props.id, device))}
                  />
                )}
              </For>
              <Show when={mine.how.device !== undefined}>
                <hr />
                <Item icon="turn" label="Turn" onClick={() => resize(() => tools.turn(props.id))} />
              </Show>
            </Popup>
          )}
        </Opener>
        <IconButton
          icon="code"
          label="Developer tools"
          keys="F12"
          pressed={mine.open()}
          disabled={page() === undefined}
          onClick={() => tools.toggle(props.id)}
        />
        <IconButton icon="fit" label="Full screen" keys="F11" disabled={!props.pages.canFill()} onClick={() => props.pages.toggleFull()} />
        <Opener icon="more" label="Browser menu" opens={["menu", "history", "bookmarks", "downloads"]} browsing={props.browsing}>
          {(anchor) => (
            <Show
              when={LISTS[props.browsing.popup()!]}
              keyed
              fallback={<PageMenu id={props.id} pages={props.pages} browsing={props.browsing} anchor={anchor} act={act} onSound={setSound} />}
            >
              {(List) => <List browsing={props.browsing} anchor={anchor} />}
            </Show>
          )}
        </Opener>
      </div>
      <div class="page-work fills" data-side={tools.side()} data-tools={mine.open() ? "" : undefined}>
      <div class="page-area fills" ref={area}>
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
        <Show
          when={broken()}
          fallback={
            <Show when={props.pages.isNew(props.id)}>
              <NewPage browsing={props.browsing} />
            </Show>
          }
        >
          {(it) => (
            <EmptyState title={it().title} text={it().text}>
              <Button kind="primary" onClick={() => act("reload")}>
                Reload
              </Button>
            </EmptyState>
          )}
        </Show>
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
      style={{ "--edge": `${unzoomed(LEAVE_FULL_EDGE)}px` }}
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
        class="popover calm"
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

/** A button in the row with the cards it can open: a press opens the first of them, and closes it. */
function Opener(
  props: Omit<IconButtonProps, "onClick" | "children"> & {
    opens: Popups[];
    count?: number;
    browsing: Browsing;
    children(anchor: () => HTMLElement): JSX.Element;
  },
) {
  let anchor!: HTMLDivElement;
  const popup = () => props.browsing.popup();
  const isOpen = () => props.opens.some((one) => one === popup());
  return (
    <div ref={anchor}>
      <IconButton
        {...props}
        expanded={isOpen()}
        onClick={() => (popup() === props.opens[0] ? props.browsing.close() : props.browsing.open(props.opens[0]!))}
      >
        <Show when={props.count}>{(count) => <span class="page-count">{Math.min(count(), 99)}</span>}</Show>
      </IconButton>
      <Show when={isOpen()}>{props.children(() => anchor)}</Show>
    </div>
  );
}
