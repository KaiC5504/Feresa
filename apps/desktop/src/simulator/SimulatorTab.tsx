import { createEffect, createSignal, For, on, onCleanup, onMount, Show } from "solid-js";
import type { Browsing } from "../browser/browsing";
import { createHolds, SendCard } from "../browser/Cards";
import { shownWhen } from "../browser/site";
import type { Attempt } from "../flows/Notice";
import { Button } from "../ui/Button";
import { Icon, type IconName } from "../ui/Icon";
import { Skeleton } from "../ui/Skeleton";
import { StatusMark } from "../ui/StatusMark";
import { isFeresas, usageOf } from "./keys";
import { createScreen } from "./screen";
import type { SimulatorOrder, SimulatorStep } from "./shell";
import type { Simulators, UsedSimulator } from "./simulators";
import { createFinger, placeOn } from "./touch";
import "./SimulatorTab.css";

const STEPS: Record<SimulatorStep, string> = {
  reaching: "Reaching the Mac",
  making: "Making Feresa’s part on the Mac, once",
  starting: "Starting",
};
const PHONE = 1320 / 2868;
const PAD = 3 / 4;
const HOME = 0;
const LOCK = 1;
const PRESS_MS = 60;
/** iOS takes a second press this soon after the first as the way to the app switcher. */
const TWICE_MS = 120;
const UPRIGHT = 1;
const TURNED_LEFT = 3;
const CARD_PICTURE_W = 300;
const SAVED_MS = 5_000;
const LINE_PX = 40;

const later = (ms: number) => new Promise((done) => setTimeout(done, ms));

/** How round a screen's corners are, as a part of its width; a phone with a Home button has none. */
const roundOf = (aspect: number) => (aspect < 0.5 ? 0.125 : aspect < 0.6 ? 0 : 0.025);

type Props = {
  sessionId: string;
  /** The session's project, whose own simulators come first. */
  project?: string;
  simulators: Simulators;
  browsing: Browsing;
  attempt: Attempt;
};

export function SimulatorTab(props: Props) {
  const [picking, setPicking] = createSignal(false);
  const udid = () => (picking() ? undefined : props.simulators.of(props.sessionId)?.udid);
  return (
    <div class="sim-tab">
      <Show
        when={udid()}
        keyed
        fallback={
          <PickSimulator
            {...props}
            onPick={(one) => {
              props.simulators.choose(props.sessionId, one);
              setPicking(false);
            }}
          />
        }
      >
        <Phone {...props} one={props.simulators.of(props.sessionId)!} onAnother={() => setPicking(true)} />
      </Show>
    </div>
  );
}

function PickSimulator(props: Props & { onPick(one: Omit<UsedSimulator, "used_ms">): void }) {
  const { simulators } = props;
  onMount(() => void simulators.look());
  const cards = () => simulators.cards(props.project);
  const others = () => (simulators.list() ?? []).filter(({ udid }) => !cards().some((card) => card.udid === udid));
  const isOn = (udid: string) => simulators.list()?.some((one) => one.udid === udid && one.on);
  return (
    <div class="sim-pick">
      <div class="sim-pick-column">
        <Show when={simulators.endedOf(props.sessionId)}>
          {(why) => (
            <p class="sim-ended" role="status">
              {why()}
            </p>
          )}
        </Show>
        <Show when={cards().length > 0}>
          <section aria-label="Your simulators">
            <h2 class="entry-section">Your simulators</h2>
            <div class="sim-cards">
              <For each={cards()}>
                {(one) => (
                  <button type="button" class="sim-card" onClick={() => props.onPick(one)}>
                    <span class="sim-card-picture">
                      <Show when={one.picture} fallback={<Icon name={one.pad ? "tablet" : "phone"} />}>
                        {(picture) => <img src={picture()} alt="" />}
                      </Show>
                    </span>
                    <span class="sim-card-name">{one.name}</span>
                    <span class="sim-card-when">
                      {isOn(one.udid) ? "Running" : one.used_ms === 0 ? one.system : shownWhen(one.used_ms)}
                    </span>
                  </button>
                )}
              </For>
            </div>
          </section>
        </Show>
        <section aria-label="On the Mac">
          <h2 class="entry-section">On the Mac</h2>
          <Show
            when={simulators.problem()}
            fallback={
              <Show
                when={simulators.list()}
                fallback={
                  <div class="sim-looking" aria-busy="true" aria-label="Asking the Mac">
                    <For each={["34%", "42%", "30%"]}>{(width) => <Skeleton width={width} height="14px" />}</For>
                  </div>
                }
              >
                <For each={others()} fallback={<p class="sim-none">No others.</p>}>
                  {(one) => (
                    <button type="button" class="sim-line" onClick={() => props.onPick(one)}>
                      <Icon name={one.pad ? "tablet" : "phone"} />
                      <span class="sim-line-name">{one.name}</span>
                      <span class="sim-line-system">{one.system}</span>
                      <Show when={one.on}>
                        <span class="sim-line-on">Running</span>
                      </Show>
                    </button>
                  )}
                </For>
              </Show>
            }
          >
            {(problem) => (
              <div class="sim-problem">
                <p>{problem()}</p>
                <Button onClick={() => void simulators.look()}>Try again</Button>
              </div>
            )}
          </Show>
        </section>
      </div>
    </div>
  );
}

function Phone(props: Props & { one: UsedSimulator; onAnother(): void }) {
  const { shell } = props.simulators;
  const { udid, name, system, pad } = props.one;
  let phone!: HTMLDivElement;
  let canvas!: HTMLCanvasElement;
  let notes!: HTMLDivElement;
  const [aspect, setAspect] = createSignal(pad ? PAD : PHONE);
  const turned = () => props.simulators.isTurned(udid);
  const [drawn, setDrawn] = createSignal(false);
  const [saving, setSaving] = createSignal(false);
  const [saved, setSaved] = createSignal<string>();
  const state = () => props.simulators.stateOf(udid);
  const running = () => state()?.state === "running" && drawn();
  const step = () => {
    const now = state();
    return now?.state === "starting" ? STEPS[now.step] : STEPS.starting;
  };
  const key = `simulator:${props.sessionId}`;

  const known = props.simulators.sizeOf(udid);
  if (known !== undefined) setAspect(known.width / known.height);

  // One that is gone says so itself.
  const send = (order: SimulatorOrder) => void shell.order(udid, order).catch(() => {});
  const finger = createFinger(send);
  const pressed = new Set<number>();
  function letGo() {
    finger.lift();
    for (const usage of pressed) send({ do: "key", usage, down: false });
    pressed.clear();
  }

  onMount(() => {
    const screen = createScreen(canvas, { first: () => setDrawn(true), lost: () => void shell.show(udid) });
    let size: { width: number; height: number } | undefined;
    onCleanup(
      shell.onPart((part) => {
        if (part.udid !== udid) return;
        if (part.kind === "size") {
          size = JSON.parse(new TextDecoder().decode(part.data)) as { width: number; height: number };
          setAspect(size.width / size.height);
        } else screen.take(part);
      }),
    );
    void props.attempt("The simulator did not start.", () => shell.show(udid));
    pictureOf = () => screen.picture(turned());
    onCleanup(() => {
      letGo();
      void shell.rest(udid);
      const picture = screen.picture(turned(), CARD_PICTURE_W);
      if (picture !== undefined) props.simulators.seen(udid, { picture, size });
      screen.close();
    });
  });
  let pictureOf: () => string | undefined = () => undefined;
  createEffect(on(running, (now) => now && phone.focus({ preventScroll: true })));

  async function press(button: number) {
    send({ do: "button", button, down: true });
    await later(PRESS_MS);
    send({ do: "button", button, down: false });
  }
  async function openSwitcher() {
    await press(HOME);
    await later(TWICE_MS);
    await press(HOME);
  }
  function turn() {
    props.simulators.turn(udid);
    send({ do: "turn", to: turned() ? TURNED_LEFT : UPRIGHT });
  }

  let savedGoes: number | undefined;
  onCleanup(() => clearTimeout(savedGoes));
  const save = () =>
    props.attempt("The picture was not saved.", async () => {
      setSaving(true);
      try {
        setSaved(await shell.save(udid, name));
        clearTimeout(savedGoes);
        savedGoes = window.setTimeout(setSaved, SAVED_MS);
      } finally {
        setSaving(false);
      }
    });
  function sendPicture() {
    const picture = pictureOf()?.split(",")[1];
    if (picture === undefined) return;
    const text = `The picture shows the screen of the iOS simulator “${name}” (${system}).`;
    props.browsing.sending.offer(key, { icon: "picture", title: "Picture of the simulator", detail: name, picture, text });
  }

  const place = (event: MouseEvent) => placeOn(canvas.getBoundingClientRect(), turned(), event.clientX, event.clientY);
  function onKey(event: KeyboardEvent, down: boolean) {
    const usage = usageOf(event.code);
    if (usage === undefined || (down && isFeresas(event))) return;
    event.preventDefault();
    event.stopPropagation();
    if (event.repeat || pressed.has(usage) === down) return;
    if (down) pressed.add(usage);
    else pressed.delete(usage);
    send({ do: "key", usage, down });
  }

  return (
    <div class="sim-stage">
      <div class="sim-row" classList={{ "is-turned": turned() }} style={{ "--a": aspect(), "--round": roundOf(aspect()) }}>
        <div class="sim-room">
          <div
            ref={phone}
            class="sim-phone"
            role="application"
            aria-label={`${name}, its screen`}
            tabindex="0"
            onKeyDown={(event) => onKey(event, true)}
            onKeyUp={(event) => onKey(event, false)}
            onBlur={letGo}
          >
            <canvas
              ref={canvas}
              onPointerDown={(event) => {
                if (event.button !== 0 || !running()) return;
                event.currentTarget.setPointerCapture(event.pointerId);
                finger.down(place(event), turned());
              }}
              onPointerMove={(event) => event.buttons & 1 && finger.move(place(event))}
              onPointerUp={() => finger.lift()}
              onPointerCancel={() => finger.lift()}
              onWheel={(event) => {
                event.preventDefault();
                if (!running()) return;
                const box = canvas.getBoundingClientRect();
                const px = event.deltaMode === WheelEvent.DOM_DELTA_LINE ? LINE_PX : 1;
                const across = (-event.deltaX * px) / box.width;
                const down = (-event.deltaY * px) / box.height;
                finger.wheel(place(event), turned() ? { x: -down, y: across } : { x: across, y: down });
              }}
            />
            <Show when={!running()}>
              <div class="sim-starting" role="status">
                <StatusMark status="running" />
                <span>{step()}</span>
              </div>
            </Show>
          </div>
        </div>
        <div class="sim-rail" role="toolbar" aria-label="Simulator" aria-orientation="vertical">
          <Tool icon={pad ? "tablet" : "phone"} label="Another simulator" onClick={props.onAnother} />
          <hr />
          <Tool icon="home" label="Home" disabled={!running()} onClick={() => void press(HOME)} />
          <Tool icon="switcher" label="App switcher" disabled={!running()} onClick={() => void openSwitcher()} />
          <Tool icon="turn" label="Turn" disabled={!running()} onClick={turn} />
          <Tool icon="lock" label="Lock" disabled={!running()} onClick={() => void press(LOCK)} />
          <hr />
          <Tool icon="photo" label="Save a picture" disabled={!running() || saving()} onClick={() => void save()} />
          <Tool icon="send" label="Send picture to chat" disabled={!running()} onClick={sendPicture} />
          <hr />
          <Tool icon="power" label="Shut down" onClick={() => void shell.shut(udid)} />
        </div>
      </div>
      <div class="page-notes" ref={notes}>
        <Notes column={() => notes} thing={() => props.browsing.sending.thing(key)} page={key} browsing={props.browsing} saved={saved()} />
      </div>
    </div>
  );
}

function Notes(props: {
  column(): HTMLElement;
  thing(): ReturnType<Browsing["sending"]["thing"]>;
  page: string;
  browsing: Browsing;
  saved?: string;
}) {
  const hold = createHolds(() => props.column());
  return (
    <>
      <Show when={props.thing()} keyed>
        {(thing) => <SendCard thing={thing} page={props.page} hold={hold} browsing={props.browsing} />}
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

function Tool(props: { icon: IconName; label: string; disabled?: boolean; onClick(): void }) {
  return (
    <button
      type="button"
      class="sim-tool"
      aria-label={props.label}
      title={props.label}
      disabled={props.disabled}
      onClick={() => props.onClick()}
    >
      <Icon name={props.icon} />
    </button>
  );
}
