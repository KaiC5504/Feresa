import type { Cdp } from "../cdp";
import { inFrames } from "./watch";

const STOP = `(() => {
  globalThis.feresaStopped = [...document.querySelectorAll("video, audio")].filter((one) => !one.paused);
  for (const one of globalThis.feresaStopped) one.pause();
})()`;
const GO_ON = `(() => {
  for (const one of globalThis.feresaStopped ?? []) one.play().catch(() => {});
  delete globalThis.feresaStopped;
})()`;

const inAll = (cdp: Cdp, script: string) =>
  Promise.all([undefined, ...cdp.frames].map((session) => inFrames(cdp, session, script).catch(() => {})));

/** What sleep stops, Chromium does not start again. This pauses it before, frames included, and `goOnPlaying` starts just that. */
export const stopPlaying = (cdp: Cdp) => inAll(cdp, STOP);
export const goOnPlaying = (cdp: Cdp) => inAll(cdp, GO_ON);
