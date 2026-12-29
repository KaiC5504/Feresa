import { type JSX, onCleanup, onMount } from "solid-js";
import { moveFocus } from "../flows/Menu";
import type { Browsing } from "./browsing";
import "./basics.css";
import "./Popup.css";

/**
 * A small card from a button in the address row, over the page. Escape closes it and hands the
 * keyboard back; a press outside `anchor`, which holds the button and the card, only closes it.
 */
export function Popup(props: {
  label: string;
  class?: string;
  menu?: boolean;
  anchor(): HTMLElement;
  browsing: Browsing;
  children: JSX.Element;
}) {
  let card!: HTMLDivElement;
  const items = () => [...card.querySelectorAll<HTMLElement>(props.menu ? "[role^=menuitem]:enabled" : "input, .entry-page")];
  const outside = (event: PointerEvent) => {
    if (!props.anchor().contains(event.target as Node)) props.browsing.dismiss();
  };

  onMount(() => {
    (items().find((item) => item.ariaChecked === "true") ?? items()[0] ?? card).focus();
    document.addEventListener("pointerdown", outside, true);
  });
  onCleanup(() => document.removeEventListener("pointerdown", outside, true));

  function onKeyDown(event: KeyboardEvent) {
    if (event.isComposing) return;
    // Home and End belong to the text in a search box.
    const typing = event.target instanceof HTMLInputElement && (event.key === "Home" || event.key === "End");
    if (event.key === "Escape") props.browsing.close();
    else if (event.key === "Tab" && props.menu) props.browsing.dismiss();
    else if (typing || !moveFocus(event, items())) return;
    event.preventDefault();
    event.stopPropagation();
  }

  // Not a dialog: those dim the window, and the page behind this one stays in view.
  return (
    <div
      ref={card}
      class={`popover page-pop ${props.class ?? ""}`}
      role={props.menu ? "menu" : "region"}
      aria-label={props.label}
      tabindex="-1"
      onKeyDown={onKeyDown}
    >
      {props.children}
    </div>
  );
}
