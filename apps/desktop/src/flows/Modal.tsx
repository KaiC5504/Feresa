import { createEffect, type JSX, onCleanup, onMount } from "solid-js";
import "./flows.css";

const FOCUSABLE = "button:not(:disabled), input:not(:disabled)";
/** The second press of a double-click on what opened a dialog lands on the dimmed page behind it. */
const DOUBLE_CLICK_MS = 500;

/**
 * The dimmed page and the box on it. Focus stays inside until it closes, then goes back where it
 * was. While it is busy it cannot be dismissed, so the outcome is shown where it was asked for.
 */
export function Modal(props: {
  class: string;
  scrimClass?: string;
  labelledBy: string;
  describedBy?: string;
  busy: boolean;
  onClose(): void;
  onKeyDown?(event: KeyboardEvent): void;
  children: JSX.Element;
}) {
  const opener = document.activeElement instanceof HTMLElement ? document.activeElement : undefined;
  const openedAt = performance.now();
  let box!: HTMLDivElement;

  onMount(() =>
    (box.querySelector<HTMLElement>("[data-autofocus]") ?? box.querySelector<HTMLElement>(FOCUSABLE))?.focus(),
  );
  onCleanup(() => opener?.focus());
  // A button that turns itself off drops the focus, and the keyboard would then miss the outcome.
  createEffect(() => {
    if (props.busy && document.activeElement?.matches(":disabled")) box.focus();
  });

  function onKeyDown(event: KeyboardEvent) {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      // A held key may have closed something inside first.
      if (!props.busy && !event.repeat) props.onClose();
      return;
    }
    if (event.key !== "Tab") return props.onKeyDown?.(event);
    const all = [...box.querySelectorAll<HTMLElement>(FOCUSABLE)];
    const [first] = all;
    const last = all.at(-1);
    const at = document.activeElement;
    // Round from one end to the other; in between the browser moves it.
    const to = first === undefined ? box : event.shiftKey ? (at === first || at === box) && last : at === last && first;
    if (!to) return;
    event.preventDefault();
    to.focus();
  }

  // A focused button that goes away or turns itself off leaves the keyboard on the page's body.
  function onStrayKey(event: KeyboardEvent) {
    if (event.target !== document.body) return;
    if ([...document.querySelectorAll('[aria-modal="true"]')].at(-1) !== box) return;
    box.focus();
    onKeyDown(event);
  }
  document.addEventListener("keydown", onStrayKey, true);
  onCleanup(() => document.removeEventListener("keydown", onStrayKey, true));

  function onScrimPress(event: PointerEvent) {
    if (event.target !== event.currentTarget || props.busy) return;
    if (performance.now() - openedAt >= DOUBLE_CLICK_MS) props.onClose();
  }

  function keepFocus(event: MouseEvent) {
    if (event.target === event.currentTarget) event.preventDefault();
  }

  return (
    <div class={`dialog-scrim ui-center ${props.scrimClass ?? ""}`} onPointerDown={onScrimPress} onMouseDown={keepFocus}>
      <div
        ref={box}
        class={props.class}
        role="dialog"
        // A press on its text leaves the keyboard here instead of on the page behind.
        tabindex="-1"
        aria-modal="true"
        aria-labelledby={props.labelledBy}
        aria-describedby={props.describedBy}
        onKeyDown={onKeyDown}
      >
        {props.children}
      </div>
    </div>
  );
}
