import type { NotifyTrouble } from "../protocol/NotifyTrouble";

/** Under the phone's drawing on the Devices page. That the owner wants none is no trouble. */
const SHORT: Record<Exclude<NotifyTrouble, "switched_off">, string> = {
  no_key: "no push key",
  key_refused: "Apple refused the key",
  denied: "off in iOS Settings",
  not_asked: "not allowed on it yet",
  no_token: "open Feresa on it",
  apple_away: "Apple not reached",
};

const WHY: Record<NotifyTrouble, string> = {
  no_key: "It gets no notifications: this device has no push key.",
  key_refused: "It gets no notifications: Apple refused the push key.",
  denied: "It gets no notifications: they are off for Feresa in its iOS Settings.",
  not_asked: "It gets no notifications yet: open Feresa on it and allow them.",
  no_token: "It gets no notifications yet: open Feresa on it once.",
  apple_away: "It gets no notifications now: this device can't reach Apple. It keeps trying.",
  switched_off: "Notifications are switched off in Feresa on it.",
};

/** The two that are mended with the push key. */
export const isAboutKey = (trouble: NotifyTrouble) => trouble === "no_key" || trouble === "key_refused";

export const cannotNotify = (trouble?: NotifyTrouble) =>
  trouble === undefined || trouble === "switched_off" ? undefined : `Can't notify it: ${SHORT[trouble]}`;

/** `refusal` is what Apple said of the key, where nothing else shows it. */
export const whyNot = (trouble: NotifyTrouble, refusal?: string) =>
  trouble === "key_refused" && refusal !== undefined ? `It gets no notifications. ${refusal}` : WHY[trouble];
