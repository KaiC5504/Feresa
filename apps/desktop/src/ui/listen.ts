import { onCleanup } from "solid-js";

type Heard<T> = T extends Window ? WindowEventMap : T extends Document ? DocumentEventMap : HTMLElementEventMap;

/** Listens for as long as the owner of this lives. */
export function listen<T extends Window | Document | HTMLElement, K extends keyof Heard<T> & string>(
  target: T,
  type: K,
  handler: (event: Heard<T>[K]) => void,
  options?: boolean | AddEventListenerOptions,
) {
  target.addEventListener(type, handler as (event: Event) => void, options);
  onCleanup(() => target.removeEventListener(type, handler as (event: Event) => void, options));
}
