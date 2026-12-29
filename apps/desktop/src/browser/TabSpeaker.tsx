import { createSignal, onCleanup, onMount, Show } from "solid-js";
import { Portal } from "solid-js/web";
import { Icon } from "../ui/Icon";
import { createPassPages } from "./passPages";
import type { PageSound } from "./shell";
import { isSilent, toggled, Volume } from "./Volume";

const SHOW_MS = 200;
/** On the way from the speaker to the card the pointer crosses the gap between them. */
const LEAVE_MS = 250;
const GAP = 6;
const EDGE = 8;

/** The speaker on a page's tab: a press mutes, and resting on it shows the volume until the pointer has left both. */
export function TabSpeaker(props: { name: string; sound: PageSound; /** The page plays, or is silent by the owner's choice. */ shown: boolean; onChange(sound: PageSound): void }) {
  let speaker!: HTMLButtonElement;
  let timer: number | undefined;
  const [open, setOpen] = createSignal(false);
  /** It stays while it is in use, also when the page has fallen silent meanwhile. */
  const [used, setUsed] = createSignal({ over: false, focused: false });
  const soon = (shows: boolean, ms: number) => {
    clearTimeout(timer);
    timer = window.setTimeout(() => setOpen(shows), ms);
  };
  const stay = () => clearTimeout(timer);
  const leave = () => soon(false, LEAVE_MS);
  onCleanup(stay);
  return (
    <Show when={props.shown || open() || used().over || used().focused}>
      <button
        ref={speaker}
        type="button"
        class="tab-speaker round"
        aria-label={`${isSilent(props.sound) ? "Unmute" : "Mute"} ${props.name}`}
        aria-expanded={open()}
        onPointerEnter={() => {
          setUsed((now) => ({ ...now, over: true }));
          soon(true, SHOW_MS);
        }}
        onPointerLeave={() => {
          setUsed((now) => ({ ...now, over: false }));
          leave();
        }}
        onFocus={(event) => {
          const focused = event.currentTarget.matches(":focus-visible");
          setUsed((now) => ({ ...now, focused }));
        }}
        onBlur={() => setUsed((now) => ({ ...now, focused: false }))}
        onClick={() => props.onChange(toggled(props.sound))}
      >
        <Icon name={isSilent(props.sound) ? "muted" : "sound"} />
      </button>
      <Show when={open()}>
        <Portal>
          <Card under={speaker} sound={props.sound} onChange={props.onChange} onStay={stay} onLeave={leave} onClose={() => setOpen(false)} />
        </Portal>
      </Show>
    </Show>
  );
}

function Card(props: { under: HTMLElement; sound: PageSound; onChange(sound: PageSound): void; onStay(): void; onLeave(): void; onClose(): void }) {
  let card!: HTMLDivElement;
  let drags = false;
  const dropped = ({ clientX, clientY }: PointerEvent) => {
    if (!drags) return;
    drags = false;
    const { left, right, top, bottom } = card.getBoundingClientRect();
    if (clientX < left || clientX > right || clientY < top || clientY > bottom) props.onLeave();
  };
  const outside = (event: PointerEvent) => {
    const at = event.target as Node;
    if (!card.contains(at) && !props.under.contains(at)) props.onClose();
  };
  const passPages = createPassPages();
  let isAway = false;
  // Only until the pointer is seen to have left, so that a press on the page is the page's.
  const onMove = ({ target }: PointerEvent) => {
    if (drags) return;
    const away = !(target instanceof Node) || (!card.contains(target) && !props.under.contains(target));
    if (away === isAway) return;
    isAway = away;
    passPages(!away);
    if (away) props.onLeave();
    else props.onStay();
  };
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key !== "Escape") return;
    // In the message box it would stop Claude as well.
    event.preventDefault();
    event.stopPropagation();
    props.onClose();
  };
  onMount(() => {
    const at = props.under.getBoundingClientRect();
    const { width } = card.getBoundingClientRect();
    card.style.left = `${Math.max(EDGE, Math.min(at.left + at.width / 2 - width / 2, innerWidth - width - EDGE))}px`;
    card.style.top = `${at.bottom + GAP}px`;
    passPages(true);
    document.addEventListener("pointermove", onMove, true);
    document.addEventListener("pointerdown", outside, true);
    document.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("pointerup", dropped, true);
    // A press in a page or another program is not heard here.
    window.addEventListener("blur", props.onClose);
  });
  onCleanup(() => {
    document.removeEventListener("pointermove", onMove, true);
    document.removeEventListener("pointerdown", outside, true);
    document.removeEventListener("keydown", onKeyDown, true);
    window.removeEventListener("pointerup", dropped, true);
    window.removeEventListener("blur", props.onClose);
  });
  return (
    <div
      ref={card}
      class="popover volume-card"
      onPointerDown={() => (drags = true)}
      onPointerEnter={() => props.onStay()}
      onPointerLeave={() => {
        if (!drags) props.onLeave();
      }}
    >
      <Volume sound={props.sound} onChange={props.onChange} />
    </div>
  );
}
