import { createEffect, createMemo, createSignal, type JSX, on, onCleanup, onMount } from "solid-js";
import "./panelMotion.css";

export type PanelPhase = "open" | "opening" | "closing" | "closed";

/** Closing, the contents fade for this long before the width starts to move. */
export const FADE_OUT_MS = 160;
export const WIDTH_MS = 420;

/** Where a panel goes when it is asked to show or hide; a snap skips the moving phases. */
export function nextPhase(phase: PanelPhase, shown: boolean, snap: boolean): PanelPhase {
  if (snap) return shown ? "open" : "closed";
  if (shown) return phase === "open" ? "open" : "opening";
  return phase === "closed" ? "closed" : "closing";
}

// jsdom has no matchMedia.
export const prefersReducedMotion = () => window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;

/**
 * A side panel that eases open and shut: it stays mounted until its close has finished, and a toggle
 * mid-way turns it round from where it is. It starts where `shown` is, without moving, and goes
 * straight to where it is asked while `snap` holds; a snap that comes mid-move ends the move there.
 */
export function createPanelMotion(shown: () => boolean, snap: () => boolean = prefersReducedMotion) {
  const wanted = createMemo(shown);
  const [phase, setPhase] = createSignal<PanelPhase>(wanted() ? "open" : "closed");
  // Mounted on its way open, the edge is laid out shut once before it widens, so the browser has a
  // width to ease from.
  const [entering, setEntering] = createSignal(false);
  let timer: ReturnType<typeof setTimeout> | undefined;

  createEffect(
    on(
      wanted,
      (now) => {
        clearTimeout(timer);
        const next = nextPhase(phase(), now, snap());
        setEntering(phase() === "closed" && next === "opening");
        setPhase(next);
        // Each turn starts a new transition from where the width is, so the wait starts over too.
        if (next === "opening") timer = setTimeout(() => setPhase("open"), WIDTH_MS);
        else if (next === "closing") timer = setTimeout(() => setPhase("closed"), FADE_OUT_MS + WIDTH_MS);
      },
      { defer: true },
    ),
  );
  // Such as a page without the panel opened while the panel closes.
  createEffect(
    on(
      createMemo(snap),
      (snapping) => {
        if (!snapping || (phase() !== "opening" && phase() !== "closing")) return;
        clearTimeout(timer);
        setEntering(false);
        setPhase(wanted() ? "open" : "closed");
      },
      { defer: true },
    ),
  );
  onCleanup(() => clearTimeout(timer));

  return {
    phase,
    mounted: () => phase() !== "closed",
    moving: () => phase() === "opening" || phase() === "closing",
    expanded: () => !entering() && (phase() === "open" || phase() === "opening"),
    entering,
    entered: () => setEntering(false),
  };
}

export type PanelMotion = ReturnType<typeof createPanelMotion>;

/**
 * The panel's outer edge, the only thing whose width moves. Its contents keep their resting width
 * (`--edge-w`), so the moving edge passes over them instead of squeezing them.
 */
export function MotionEdge(props: {
  motion: PanelMotion;
  class: string;
  width: string;
  /** The width it eases to when shut, the same room the layout leaves once it is gone. */
  shut: string;
  /** Takes the keyboard when the panel closes with focus inside it. */
  toggle?: () => HTMLElement | undefined;
  children: JSX.Element;
}) {
  let edge!: HTMLDivElement;
  onMount(() => {
    if (!props.motion.entering()) return;
    edge.getBoundingClientRect();
    props.motion.entered();
  });

  // Focus moves out before the panel goes inert, or the browser would drop it on the page.
  const handOverFocus = () => {
    if (!edge.contains(document.activeElement)) return;
    const toggle = props.toggle?.();
    if (toggle?.isConnected) toggle.focus();
    else (document.activeElement as HTMLElement).blur();
  };
  createEffect(() => {
    const closing = props.motion.phase() === "closing";
    if (closing) handOverFocus();
    edge.toggleAttribute("inert", closing);
  });
  // A snap shut has no closing phase: the panel goes at once, so focus moves as it does.
  onCleanup(handOverFocus);

  return (
    <div
      ref={edge}
      class={`motion-edge ${props.class}`}
      data-motion={props.motion.phase()}
      data-expanded={props.motion.expanded() ? "" : undefined}
      style={{
        "--edge-w": props.width,
        "--fade-ms": `${FADE_OUT_MS}ms`,
        "--width-ms": `${WIDTH_MS}ms`,
        width: props.motion.expanded() ? props.width : props.shut,
      }}
    >
      {props.children}
    </div>
  );
}

/**
 * Where a panel's button waits in the tab row while the panel is hidden. It opens as the panel's
 * edge closes and shuts as the panel opens, easing only while the panel moves, so at start and
 * with reduced motion it is simply there or not.
 */
export function ToggleSlot(props: { side: "start" | "end"; open: boolean; moving: boolean; children: JSX.Element }) {
  return (
    <div
      class={`toggle-slot ui-row toggle-slot-${props.side}`}
      data-open={props.open ? "" : undefined}
      data-moving={props.moving ? "" : undefined}
      inert={!props.open}
      aria-hidden={props.open ? undefined : "true"}
      style={{ "--fade-ms": `${FADE_OUT_MS}ms`, "--width-ms": `${WIDTH_MS}ms` }}
    >
      {props.children}
    </div>
  );
}
