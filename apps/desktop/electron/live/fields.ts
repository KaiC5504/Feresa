import type { Cdp } from "../cdp";
import { PICKER } from "../pages/pickers";
import { runIn } from "../pages/watch";
import type { LookedAskKind } from "../../src/protocol/LookedAskKind";
import type { OwnerReply } from "../../src/protocol/OwnerReply";
import { everywhere, type Place } from "./everywhere";

const MOST_OPTIONS = 1_000;
const MOST_LETTERS = 200;
/** The page can be busy with the press. */
const CAUGHT_WITHIN = 2_000;
/** Ends before the file dialogs are left to the PC again (`OPENS_WITHIN`), as a file picker that is caught opens one. */
const LISTENS_FOR = 900;

/**
 * Chromium draws a drop-down, a calendar and a colour picker in a window of its own, on the PC's screen and in no picture
 * of the page, and lets go of the other picks in a list of several without Ctrl. The press that would open one is taken
 * from it, and only that one: the listeners end by themselves, as a page that hangs is not reached to end them. A list
 * styled as `base-select` is drawn in the page itself.
 */
const CATCHES = `(() => {
  globalThis.feresaField?.end();
  const caught = globalThis.feresaField = {};
  const isList = (at) => at instanceof HTMLSelectElement && !at.matches(":disabled") && (at.multiple || at.size <= 1) && getComputedStyle(at).appearance !== "base-select";
  const isField = (at) => at instanceof HTMLInputElement && !at.matches(":disabled") && (at.type === "color" || (["date", "time", "datetime-local", "month", "week"].includes(at.type) && !at.readOnly));
  const listOf = (event) => event.composedPath().find((one) => one instanceof HTMLSelectElement);
  // An option that is greyed out hears of no mouse.
  const point = (event) => {
    const list = event.isTrusted && event.composedPath()[0].matches?.(":disabled") ? listOf(event) : undefined;
    if (isList(list)) caught.at = list;
  };
  const press = (event) => {
    if (!event.isTrusted) return;
    const list = listOf(event);
    const at = list ?? event.composedPath()[0];
    if (!isList(at) && !isField(at)) return;
    event.preventDefault();
    at.focus({ preventScroll: true });
    if (list) caught.at = list;
  };
  // A label's click comes here too, and a colour field also opens by a script's.
  const click = (event) => {
    const [at] = event.composedPath();
    if (!isField(at) || !(event.isTrusted || at.type === "color")) return;
    event.preventDefault();
    caught.at = at;
  };
  const shows = (event) => {
    const [at] = event.composedPath();
    if (at !== window) {
      if (caught.isOver || !(isList(at) || isField(at))) return;
      caught.at = at;
    }
    event.preventDefault();
  };
  caught.stop = () => {
    caught.isOver = true;
    removeEventListener("pointerdown", point, true);
    removeEventListener("mousedown", press, true);
    removeEventListener("click", click, true);
  };
  caught.end = () => {
    caught.stop();
    removeEventListener("${PICKER}", shows, true);
  };
  setTimeout(caught.end, ${LISTENS_FOR});
  addEventListener("pointerdown", point, true);
  addEventListener("mousedown", press, true);
  addEventListener("click", click, true);
  addEventListener("${PICKER}", shows, true);
})()`;

const CAUGHT = `(() => {
  const caught = globalThis.feresaField;
  caught?.stop();
  const { at } = caught ?? {};
  if (at === undefined) return null;
  const short = (text) => (text ?? "").replace(/\\s+/g, " ").trim().slice(0, ${MOST_LETTERS});
  const labelled = (at.getAttribute("aria-labelledby") ?? "").split(/\\s+/).map((id) => id && at.getRootNode().getElementById?.(id)?.textContent);
  const label = [...(at.labels?.[0]?.childNodes ?? [])].filter((node) => !node.contains(at)).map((node) => node.textContent);
  const titled = (otherwise) => [labelled.join(" "), at.getAttribute("aria-label"), label.join(" "), at.title].map(short).find((text) => text !== "") ?? otherwise;
  if (at instanceof HTMLSelectElement) {
    caught.options = [...at.options].filter((option) => getComputedStyle(option).display !== "none").slice(0, ${MOST_OPTIONS});
    const options = caught.options.map((option) => {
      const group = option.closest("optgroup");
      return { text: short(option.label), ...(group ? { group: short(group.label) } : {}), chosen: option.selected, disabled: option.disabled || group?.disabled === true };
    });
    if (options.length === 0) return null;
    return { kind: "list", title: titled(at.multiple ? "Choose some" : "Choose one"), options, several: at.multiple };
  }
  if (at.type === "color") return { kind: "color", title: titled("Choose a colour"), value: at.value };
  const probe = document.createElement("input");
  probe.type = at.type;
  const valid = (value) => ((probe.value = value), probe.value.replace(/\\.\\d+$/, ""));
  const [min, max] = [valid(at.min), valid(at.max)];
  const from = min || valid(at.defaultValue);
  const own = parseFloat(at.step);
  const step = at.step.toLowerCase() === "any" ? undefined : own > 0 ? own : /time/.test(at.type) ? 60 : 1;
  return {
    kind: "moment",
    title: titled({ time: "Choose a time", month: "Choose a month", week: "Choose a week" }[at.type] ?? "Choose a date"),
    of: at.type === "datetime-local" ? "date_time" : at.type,
    value: valid(at.value),
    ...(min && { min }),
    ...(max && { max }),
    ...(step && { step }),
    ...(from && { from }),
    required: at.required,
  };
})()`;

const GIVES = `(({ picks, text }) => {
  const { at, options } = globalThis.feresaField ?? {};
  if (!at?.isConnected || at.matches(":disabled")) return "gone";
  if (picks !== undefined) {
    const chosen = picks.map((place) => options?.[place]);
    if (chosen.some((option) => option?.closest("select") !== at || option.matches(":disabled"))) return "gone";
    const before = options.map((option) => option.selected);
    if (at.multiple) for (const option of options) option.selected = option.matches(":disabled") ? option.selected : chosen.includes(option);
    else if (chosen.length > 0) chosen[0].selected = true;
    if (options.every((option, place) => option.selected === before[place])) return "same";
  } else {
    if (!(at instanceof HTMLInputElement)) return "gone";
    const before = at.value;
    at.value = text;
    if (text !== "" && at.value === "") {
      at.value = before;
      return "gone";
    }
    if (at.value === before) return "same";
  }
  at.dispatchEvent(new Event("input", { bubbles: true, composed: true }));
  at.dispatchEvent(new Event("change", { bubbles: true }));
  return "given";
})`;

export type Caught = { at: Place; what: Extract<LookedAskKind, { kind: "list" | "moment" | "color" }> };
export type Given = Extract<OwnerReply, { reply: "pick" | "picks" | "text" }>;

export const catchFields = (cdp: Cdp) => everywhere(cdp, CATCHES);

/** The field whose picker the press since `catchFields` would have opened. */
export async function caughtField(cdp: Cdp): Promise<Caught | undefined> {
  const [caught] = await everywhere<Caught["what"]>(cdp, CAUGHT, CAUGHT_WITHIN);
  return caught && { at: { session: caught.session, frame: caught.frame }, what: caught.value };
}

export async function giveField(cdp: Cdp, { at: { session, frame }, what }: Caught, given: Given) {
  const value = given.reply === "text" ? { text: given.text } : { picks: given.reply === "pick" ? [given.at] : given.at };
  const done = await runIn<string>(cdp, session, frame, `${GIVES}(${JSON.stringify(value)})`).catch(() => "gone");
  if (done === "gone") throw new Error(`This ${what.kind === "list" ? "list" : "field"} has changed on the page. Tap it again.`);
}
