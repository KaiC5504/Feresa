import { createSignal, onCleanup, onMount, Show } from "solid-js";
import { Portal } from "solid-js/web";
import { Icon } from "../ui/Icon";
import type { PageSound } from "./shell";
import { isSilent, toggled, Volume } from "./Volume";

const SHOW_MS = 200;
/** On the way from the speaker to the card the pointer crosses the gap between them. */
const LEAVE_MS = 250;
const GAP = 6;
const EDGE = 8;

/** The speaker on a page's tab: a press mutes, and resting on it shows the volume until the pointer has left both. */
export function TabSpeaker(props: { name: string; sound: PageSound; onChange(sound: PageSound): void }) {
  let speaker!: HTMLButtonElement;
  let timer: number | undefined;
  const [open, setOpen] = createSignal(false);
  const soon = (shows: boolean, ms: number) => {
    clearTimeout(timer);
    timer = window.setTimeout(() => setOpen(shows), ms);
  };
  const stay = () => clearTimeout(timer);
  const leave = () => soon(false, LEAVE_MS);
  onCleanup(stay);
  return (
    <>
      <button
        ref={speaker}
        type="button"
        class="tab-speaker"
        aria-label={`${isSilent(props.sound) ? "Unmute" : "Mute"} ${props.name}`}
        aria-expanded={open()}
        onPointerEnter={() => soon(true, SHOW_MS)}
        onPointerLeave={leave}
        onClick={() => props.onChange(toggled(props.sound))}
      >
        <Icon name={isSilent(props.sound) ? "muted" : "sound"} />
      </button>
      <Show when={open()}>
        <Portal>
          <Card under={speaker} sound={props.sound} onChange={props.onChange} onEnter={stay} onLeave={leave} onClose={() => setOpen(false)} />
        </Portal>
      </Show>
    </>
  );
}

function Card(props: { under: HTMLElement; sound: PageSound; onChange(sound: PageSound): void; onEnter(): void; onLeave(): void; onClose(): void }) {
  let card!: HTMLDivElement;
  let drags = false;
  let isOver = false;
  const dropped = () => {
    if (drags && !isOver) props.onLeave();
    drags = false;
  };
  const outside = (event: PointerEvent) => {
    const at = event.target as Node;
    if (!card.contains(at) && !props.under.contains(at)) props.onClose();
  };
  const onKeyDown = (event: KeyboardEvent) => event.key === "Escape" && props.onClose();
  onMount(() => {
    const at = props.under.getBoundingClientRect();
    const { width } = card.getBoundingClientRect();
    card.style.left = `${Math.max(EDGE, Math.min(at.left + at.width / 2 - width / 2, innerWidth - width - EDGE))}px`;
    card.style.top = `${at.bottom + GAP}px`;
    document.addEventListener("pointerdown", outside, true);
    document.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("pointerup", dropped, true);
    // A press in a page or another program is not heard here.
    window.addEventListener("blur", props.onClose);
  });
  onCleanup(() => {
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
      onPointerEnter={() => {
        isOver = true;
        props.onEnter();
      }}
      onPointerLeave={() => {
        isOver = false;
        if (!drags) props.onLeave();
      }}
    >
      <Volume sound={props.sound} onChange={props.onChange} />
    </div>
  );
}
