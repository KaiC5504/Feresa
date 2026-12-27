import { onCleanup } from "solid-js";

const passing = new Set<object>();

/**
 * A page takes the pointer for itself: Feresa hears nothing of it there, not even that it left what it was on. While
 * this is set, by whoever needs it, the pages in the window let it through.
 */
export function createPassPages(): (on: boolean) => void {
  const own = {};
  const pass = (on: boolean) => {
    if (on) passing.add(own);
    else passing.delete(own);
    document.body.classList.toggle("passes-pages", passing.size > 0);
  };
  onCleanup(() => pass(false));
  return pass;
}
