import type { Cdp } from "../cdp";
import { runIn } from "../pages/watch";
import type { LookedAskKind } from "../../src/protocol/LookedAskKind";
import { everywhere, type Place } from "./everywhere";

const MOST_OPTIONS = 1_000;
const MOST_LETTERS = 200;
/** The page can be busy with the press. */
const CAUGHT_WITHIN = 2_000;

/**
 * Chromium draws a drop-down in a window of its own, on the PC's screen and in no picture of the page. The press that
 * would open one is taken from it, and only that one: the listener ends by itself, as a page that hangs is not reached to
 * end it. One styled as `base-select` is drawn in the page itself.
 */
const CATCHES = `(() => {
  globalThis.feresaList?.stop();
  const hear = (event) => {
    const [select] = event.composedPath();
    if (!event.isTrusted || !(select instanceof HTMLSelectElement) || select.multiple || select.size > 1) return;
    if (select.matches(":disabled") || getComputedStyle(select).appearance === "base-select") return;
    event.preventDefault();
    select.focus({ preventScroll: true });
    globalThis.feresaList.select = select;
  };
  const stop = () => removeEventListener("mousedown", hear, true);
  globalThis.feresaList = { stop };
  setTimeout(stop, 1_000);
  addEventListener("mousedown", hear, true);
})()`;

const CAUGHT = `(() => {
  const list = globalThis.feresaList;
  list?.stop();
  const { select } = list ?? {};
  if (select === undefined) return null;
  const short = (text) => (text ?? "").replace(/\\s+/g, " ").trim().slice(0, ${MOST_LETTERS});
  const labelled = (select.getAttribute("aria-labelledby") ?? "").split(/\\s+/).map((id) => id && select.getRootNode().getElementById(id)?.textContent);
  const label = [...(select.labels?.[0]?.childNodes ?? [])].filter((node) => !node.contains(select)).map((node) => node.textContent);
  const title = [labelled.join(" "), select.getAttribute("aria-label"), label.join(" "), select.title].map(short).find((text) => text !== "");
  list.options = [...select.options].filter((option) => getComputedStyle(option).display !== "none").slice(0, ${MOST_OPTIONS});
  const options = list.options.map((option) => {
    const group = option.closest("optgroup");
    return { text: short(option.label), ...(group ? { group: short(group.label) } : {}), chosen: option.selected, disabled: option.disabled || group?.disabled === true };
  });
  return { title: title ?? "Choose one", options };
})()`;

const PICKS = `((at) => {
  const { select, options } = globalThis.feresaList ?? {};
  const option = options?.[at];
  if (!select?.isConnected || option?.closest("select") !== select || option.matches(":disabled")) return "gone";
  if (option.selected) return "same";
  option.selected = true;
  select.dispatchEvent(new Event("input", { bubbles: true, composed: true }));
  select.dispatchEvent(new Event("change", { bubbles: true }));
  return "picked";
})`;

export type Caught = { at: Place; what: Extract<LookedAskKind, { kind: "list" }> };

export const catchLists = (cdp: Cdp) => everywhere(cdp, CATCHES);

/** The list the press since `catchLists` would have opened. */
export async function caughtList(cdp: Cdp): Promise<Caught | undefined> {
  const [caught] = await everywhere<Omit<Caught["what"], "kind">>(cdp, CAUGHT, CAUGHT_WITHIN);
  if (caught === undefined || caught.value.options.length === 0) return undefined;
  const { session, frame, value } = caught;
  return { at: { session, frame }, what: { kind: "list", ...value } };
}

export async function pickIn(cdp: Cdp, { session, frame }: Place, option: number) {
  const done = await runIn<string>(cdp, session, frame, `${PICKS}(${option})`).catch(() => "gone");
  if (done === "gone") throw new Error("This list has changed on the page. Tap it again.");
}
