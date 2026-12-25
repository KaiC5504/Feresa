import { type Accessor, createEffect, createMemo, createSignal, type JSX, Match, on, onCleanup, onMount, Show, Switch, untrack } from "solid-js";
import type { Browsing } from "../browser/browsing";
import { createHolds, SendCard, WorkCard, WorkLogo } from "../browser/Cards";
import type { Attempt } from "../flows/Notice";
import type { ScreenButton } from "../protocol/ScreenButton";
import { isFeresas } from "../simulator/keys";
import { Button } from "../ui/Button";
import { Icon, type IconName } from "../ui/Icon";
import { StatusMark } from "../ui/StatusMark";
import type { ClaudeScreens } from "./claude";
import type { DeviceScreen, ScreenState } from "./device";
import { cursorOf, edgeOf, placeIn, shownSize } from "./place";
import type { Screens } from "./screens";
import "./ScreenTab.css";

const BUTTONS: ScreenButton[] = ["left", "middle", "right", "back", "forward"];
/** The buttons come up when the pointer is pushed against the bottom, not on its way to the taskbar there. */
const EDGE_PX = 14;
const PILL_PX = 42;
const TASKBAR_PX = 60;
const GOES_AFTER_MS = 500;
/** They show themselves this long with the first picture. */
const INTRODUCED_MS = 2_500;
const SAVED_MS = 5_000;
/** Of a picture for the chat, its longer side. */
const SENT_PX = 2_000;
const LINE_PX = 40;
const NOTCH_PX = 100;
const NOTCH = 120;

type Props = {
  sessionId: string;
  deviceId: string;
  screens: Screens;
  browsing: Browsing;
  claude?: ClaudeScreens;
  attempt: Attempt;
  onClose(): void;
};

export function ScreenTab(props: Props) {
  const { screens, deviceId } = untrack(() => ({ screens: props.screens, deviceId: props.deviceId }));
  const screen = screens.of(deviceId);
  const name = () => screens.nameOf(deviceId);
  const live = () => screen.state().is === "on" && screen.drawn();
  const key = `screen:${props.sessionId}`;
  let tab!: HTMLDivElement;
  let stage!: HTMLDivElement;
  let notes!: HTMLDivElement;

  createEffect(() => {
    const seen = screens.seen();
    // How the screen is may not call for another try, which would never end.
    untrack(() => {
      screen.look("owner", seen);
      if (seen) screen.retry();
    });
  });
  onCleanup(() => screen.look("owner", false));

  const [room, setRoom] = createSignal({ width: 0, height: 0 });
  onMount(() => {
    stage.append(screen.canvas);
    const observer = new ResizeObserver(() => setRoom({ width: stage.clientWidth, height: stage.clientHeight }));
    observer.observe(stage);
    onCleanup(() => {
      observer.disconnect();
      // Another tab of the same device may have taken it already.
      if (screen.canvas.parentElement === stage) screen.canvas.remove();
    });
  });

  const picture = () => screen.ready() ?? { width: 16, height: 9 };
  const shown = createMemo(() => shownSize(picture(), room(), screens.isReal(deviceId), devicePixelRatio));
  /** Where the pointer was last, for a picture larger than its room. */
  const [pointed, setPointed] = createSignal({ x: 0.5, y: 0.5 });
  createEffect(() => {
    const { style } = screen.canvas;
    const { width, height } = shown();
    const whole = (length: number) => Math.round(length * devicePixelRatio) / devicePixelRatio;
    style.width = `${width}px`;
    style.height = `${height}px`;
    style.translate = `${whole(edgeOf(width, room().width, pointed().x))}px ${whole(edgeOf(height, room().height, pointed().y))}px`;
  });
  /** In the room under the picture where there is enough, and otherwise above the taskbar there, which stays within reach. */
  const pillBottom = () => {
    const under = Math.max(0, (room().height - shown().height) / 2);
    return under >= PILL_PX ? (under - PILL_PX) / 2 : under + TASKBAR_PX;
  };
  const cursor = () => (live() ? cursorOf(screen.pointer(), shown().width / picture().width) : "default");

  const [focused, setFocused] = createSignal(false);
  createEffect(on(live, (now) => now && focusStage()));
  // Said again with each connection, which may have missed what was copied before it.
  createEffect(() => screen.clipboard.focus(focused() && live()));
  onCleanup(() => screen.clipboard.focus(false));
  function focusStage() {
    // A box the owner writes in, or a menu, keeps the keyboard.
    const at = document.activeElement;
    if (at === null || at === document.body || tab.contains(at)) stage.focus({ preventScroll: true });
  }

  const hands = createHands(screen, () => ({ room: room(), shown: shown() }), () => stage, setPointed);
  onCleanup(hands.letGo);

  const pill = createPill(live);
  const work = () => props.claude?.atWork(props.sessionId)?.work;
  // The logo is beside the buttons, so they come up for a moment to show it.
  const isShort = createMemo(() => work() !== undefined && props.browsing.claudeCard.short());
  createEffect(() => isShort() && pill.introduce());
  const [saving, setSaving] = createSignal(false);
  const [saved, setSaved] = createSignal<string>();
  let savedGoes: number | undefined;
  onCleanup(() => clearTimeout(savedGoes));
  const save = () =>
    props.attempt("The picture was not saved.", async () => {
      setSaving(true);
      try {
        setSaved(await screens.save(name(), await screen.whole()));
        clearTimeout(savedGoes);
        savedGoes = window.setTimeout(setSaved, SAVED_MS);
      } finally {
        setSaving(false);
      }
    });
  function sendPicture() {
    const data = screen.picture(SENT_PX)?.split(",")[1];
    if (data === undefined) return;
    const text = `The picture shows the screen of my other computer “${name()}”.`;
    props.browsing.sending.offer(key, { icon: "picture", title: "Picture of the screen", detail: name(), picture: data, text });
  }
  const own = () => screens.ownScreen(deviceId);
  const real = () => screens.isReal(deviceId);

  return (
    <div
      ref={tab}
      class="screen-tab"
      onPointerMove={(event) => pill.pointed(event.buttons === 0 && event.clientY >= tab.getBoundingClientRect().bottom - EDGE_PX)}
      onPointerLeave={() => pill.pointed(false)}
    >
      {/* Before the screen, which keeps the Tab key for itself. */}
      <div
        class="screen-pill"
        classList={{ "is-up": pill.isUp() }}
        style={{ bottom: `${pillBottom()}px` }}
        role="toolbar"
        aria-label={`${name()}’s screen`}
        onPointerEnter={() => pill.over(true)}
        onPointerLeave={() => pill.over(false)}
        // The keyboard stays with the screen.
        onMouseDown={(event) => event.preventDefault()}
      >
        <WorkLogo apart work={work()} browsing={props.browsing} />
        <Tool
          icon="moon"
          label={own() ? `Turn ${name()}’s own screen off` : `Turn ${name()}’s own screen on`}
          pressed={!own()}
          onClick={() => screens.setOwnScreen(deviceId, !own())}
        />
        <Tool icon="fit" label={real() ? "Fit it in the tab" : "Show it in real size"} pressed={!real()} onClick={() => screens.setReal(deviceId, !real())} />
        <hr />
        <Tool icon="photo" label="Save a picture" disabled={!live() || saving()} onClick={() => void save()} />
        <Tool icon="send" label="Send picture to chat" disabled={!live()} onClick={sendPicture} />
        <hr />
        <Tool icon="power" label="Disconnect" onClick={() => props.onClose()} />
      </div>
      <div
        ref={stage}
        class="screen-stage"
        role="application"
        aria-label={`${name()}, its screen`}
        tabindex="0"
        style={{ cursor: cursor() }}
        onFocus={() => setFocused(true)}
        onBlur={() => {
          setFocused(false);
          hands.letGo();
        }}
        onKeyDown={(event) => live() && hands.key(event, true)}
        onKeyUp={(event) => hands.key(event, false)}
        onPointerDown={(event) => event.currentTarget.setPointerCapture(event.pointerId)}
        onMouseDown={(event) => {
          event.preventDefault();
          stage.focus({ preventScroll: true });
          if (live()) hands.button(event, true);
        }}
        onMouseUp={(event) => {
          event.preventDefault();
          hands.button(event, false);
        }}
        onMouseMove={(event) => live() && hands.move(event)}
        onContextMenu={(event) => event.preventDefault()}
        onWheel={(event) => {
          event.preventDefault();
          if (live()) hands.wheel(event);
        }}
      />
      <Show when={!live()}>
        <Over state={screen.state()} name={name()} hasPicture={screen.changes() > 0} onSetUp={() => void screen.setUp()} onAgain={screen.open} />
      </Show>
      <Show when={live() && screen.guarded()}>
        <div class="screen-guarded" role="status">
          <Icon name="lock" />
          <span>Lock screen or admin prompt</span>
        </div>
      </Show>
      <div class="page-notes" ref={notes}>
        <Notes {...props} column={() => notes} tab={key} saved={saved()} />
      </div>
    </div>
  );
}

/** The owner's mouse and keys, on their way there. */
function createHands(
  screen: DeviceScreen,
  sizes: Accessor<{ room: { width: number; height: number }; shown: { width: number; height: number } }>,
  stage: () => HTMLElement,
  setPointed: (at: { x: number; y: number }) => void,
) {
  const keys = new Set<string>();
  const buttons = new Set<ScreenButton>();
  let rest = { x: 0, y: 0 };

  function move(event: MouseEvent) {
    const box = stage().getBoundingClientRect();
    const { room, shown } = sizes();
    const [x, y] = [event.clientX - box.left, event.clientY - box.top];
    const at = placeIn(room, shown, x, y);
    setPointed({ x: x / room.width, y: y / room.height });
    if (!at.inside && buttons.size === 0) return false;
    screen.send({ ask: "move", x: at.x, y: at.y });
    return true;
  }

  return {
    move,
    button(event: MouseEvent, down: boolean) {
      const button = BUTTONS[event.button];
      if (button === undefined || buttons.has(button) === down) return;
      if (!move(event) && down) return;
      if (down) buttons.add(button);
      else buttons.delete(button);
      screen.send({ ask: "button", button, down });
    },
    wheel(event: WheelEvent) {
      const px = event.deltaMode === WheelEvent.DOM_DELTA_LINE ? LINE_PX : 1;
      const [across, down] = [(event.deltaX * px * NOTCH) / NOTCH_PX, (-event.deltaY * px * NOTCH) / NOTCH_PX];
      // With Shift held Chromium has turned it on its side already, and the program there does so again.
      const turned = event.shiftKey && down === 0;
      rest = { x: rest.x + (turned ? 0 : across), y: rest.y + (turned ? -across : down) };
      const [x, y] = [Math.trunc(rest.x), Math.trunc(rest.y)];
      rest = { x: rest.x - x, y: rest.y - y };
      if (x !== 0 || y !== 0) screen.send({ ask: "wheel", x, y });
    },
    key(event: KeyboardEvent, down: boolean) {
      const { code } = event;
      if (code === "" || (down && isFeresas(event))) return;
      event.preventDefault();
      event.stopPropagation();
      if (!down && !keys.has(code)) return;
      // A held key goes over again and again, as it repeats only here.
      if (down) keys.add(code);
      else keys.delete(code);
      screen.send({ ask: "key", code, down });
    },
    letGo() {
      if (keys.size + buttons.size === 0) return;
      keys.clear();
      buttons.clear();
      screen.send({ ask: "let_go" });
    },
  };
}

/** When the buttons at the bottom are up. */
function createPill(live: Accessor<boolean>) {
  const [isUp, setUp] = createSignal(false);
  let [near, over] = [false, false];
  let goes: number | undefined;
  onCleanup(() => clearTimeout(goes));
  function look(after = GOES_AFTER_MS) {
    clearTimeout(goes);
    if (near || over) setUp(true);
    else goes = window.setTimeout(() => setUp(false), after);
  }
  function introduce() {
    setUp(true);
    look(INTRODUCED_MS);
  }
  createEffect(on(live, (now, before) => now && before !== true && introduce()));
  return {
    isUp,
    introduce,
    pointed(now: boolean) {
      if (now === near) return;
      near = now;
      look();
    },
    over(now: boolean) {
      over = now;
      look();
    },
  };
}

function Over(props: { state: ScreenState; name: string; hasPicture: boolean; onSetUp(): void; onAgain(): void }) {
  const failed = () => {
    const { state } = props;
    return state.is === "away" || state.is === "ended" || state.is === "update" ? state : undefined;
  };
  const Busy = (busy: { children: JSX.Element }) => (
    <div class="screen-busy" role="status">
      <StatusMark status="running" />
      <span>{busy.children}</span>
    </div>
  );
  return (
    <div class="screen-over" classList={{ "has-picture": props.hasPicture }}>
      <Switch fallback={<Busy>Connecting to {props.name}</Busy>}>
        <Match when={props.state.is === "setting_up"}>
          <Busy>Setting up {props.name}. Say yes to Windows there.</Busy>
        </Match>
        <Match when={props.state.is === "not_set_up" && props.state}>
          {(state) => (
            <div class="screen-says">
              <Icon name="laptop" />
              <h2>Set up {props.name} once</h2>
              <p>Feresa puts in the part that shows its screen here. Windows on {props.name} asks once for permission.</p>
              <Show when={state().why}>{(why) => <p class="screen-why" role="status">{why()}</p>}</Show>
              <Button kind="primary" onClick={props.onSetUp}>
                Set up on {props.name}
              </Button>
            </div>
          )}
        </Match>
        <Match when={failed()}>
          {(state) => (
            <div class="screen-says">
              <Icon name="laptop" />
              <h2>{state().is === "ended" ? `${props.name} ended this` : state().is === "update" ? "One of the two needs an update" : `${props.name} is out of reach`}</h2>
              <p role="status">{state().why}</p>
              <Button onClick={props.onAgain}>Try again</Button>
            </div>
          )}
        </Match>
      </Switch>
    </div>
  );
}

function Notes(props: Props & { column(): HTMLElement; tab: string; saved?: string }) {
  const hold = createHolds(() => props.column());
  return (
    <>
      <Show when={props.claude?.atWork(props.sessionId)}>
        {(at) => <WorkCard label="Claude on this screen" work={at().work} hold={hold} claude={props.claude!} browsing={props.browsing} />}
      </Show>
      <Show when={props.browsing.sending.thing(props.tab)} keyed>
        {(thing) => <SendCard thing={thing} page={props.tab} hold={hold} browsing={props.browsing} />}
      </Show>
      <Show when={props.saved}>
        {(file) => (
          <div class="popover page-note" role="status">
            <Icon name="photo" />
            <span class="page-note-what">Saved in Downloads: {file()}</span>
          </div>
        )}
      </Show>
    </>
  );
}

function Tool(props: { icon: IconName; label: string; pressed?: boolean; disabled?: boolean; onClick(): void }) {
  return (
    <button
      type="button"
      class="screen-tool"
      aria-label={props.label}
      aria-pressed={props.pressed}
      title={props.label}
      disabled={props.disabled}
      onClick={() => props.onClick()}
    >
      <Icon name={props.icon} />
    </button>
  );
}
