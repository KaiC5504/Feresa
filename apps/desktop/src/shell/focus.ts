import { createSignal } from "solid-js";

/** The keyboard is in the window that has the web pages after an update. To the owner that is Feresa's, too. */
export const [pagesFocused, setPagesFocused] = createSignal(false);
