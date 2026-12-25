import { batch, createSignal } from "solid-js";
import type { ScreenAsk } from "../protocol/ScreenAsk";
import type { ScreenTold } from "../protocol/ScreenTold";
import { messageOf } from "../state/app";
import { shareClipboard } from "./clipboard";
import { isSameScreen, measureScreen, type ScreenHere } from "./measure";
import type { ScreenShell } from "./shell";
import { createSound } from "./sound";
import { createVideo } from "./video";

/** `crates/protocol/src/screen.rs` says what these mean. */
const PICTURE = 1;
const SOUND = 2;
const PICTURE_HEAD = 6;
const UPDATE = 4001;
const NOT_SET_UP = 4002;
const SET_UP = 4003;
const AWAY = 4000;

const FIRST_AGAIN_MS = 500;
const LAST_AGAIN_MS = 15_000;
/** After so many in a row the owner is told. */
const QUIET_DROPS = 3;
const KEY_FRAME_EVERY_MS = 500;
const DROPPED = "The connection dropped.";

export type ScreenState =
  | { is: "connecting" | "on" | "setting_up" }
  /** `why` when setting it up did not work. */
  | { is: "not_set_up"; why?: string }
  | { is: "away" | "update" | "ended"; why: string };

type Ready = Extract<ScreenTold, { told: "ready" }>;
type Pointer = Extract<ScreenTold, { told: "pointer" }>;
/** Who wants its pictures. */
type Looker = "owner" | "claude";

/** Another device's screen, over one connection for everything here that shows or uses it. */
export function createDeviceScreen(
  deviceId: string,
  shell: ScreenShell,
  /** What this device is called there, and whether its own screen stays on. */
  wants: () => { from: string; ownScreen: boolean },
) {
  const [state, setState] = createSignal<ScreenState>({ is: "connecting" });
  const [ready, setReady] = createSignal<Ready>();
  const [pointer, setPointer] = createSignal<Pointer>();
  /** Not known before the device has said so. */
  const [guarded, setGuarded] = createSignal<boolean>();
  /** Whether a picture of this connection is on the canvas. */
  const [drawn, setDrawn] = createSignal(false);

  const lookers = new Set<Looker>();
  let socket: WebSocket | undefined;
  /** Counts the connections, so that a late word of an earlier one is known as such. */
  let turn = 0;
  let begun = false;
  let closed = false;
  let drops = 0;
  let again: number | undefined;
  let started: ScreenHere | undefined;
  let ended: string | undefined;
  let askedKey = -Infinity;
  let askingKey: number | undefined;
  let watchedFrom = { at: 0, changes: 0 };

  function send(ask: ScreenAsk): boolean {
    if (socket?.readyState !== WebSocket.OPEN) return false;
    socket.send(JSON.stringify(ask));
    return true;
  }

  /** Not too often, but always in the end: without one no picture may come any more. */
  function askKeyFrame() {
    if (askingKey !== undefined) return;
    const wait = Math.max(0, askedKey + KEY_FRAME_EVERY_MS - performance.now());
    askingKey = window.setTimeout(() => {
      askingKey = undefined;
      askedKey = performance.now();
      send({ ask: "key_frame" });
    }, wait);
  }

  const video = createVideo({
    drawn: () => setDrawn(true),
    shown: (seq) => send({ ask: "shown", seq }),
    lost: askKeyFrame,
  });
  const sound = createSound();
  const clipboard = shareClipboard(send, shell.copied);

  function heard(told: ScreenTold) {
    switch (told.told) {
      case "ready":
        drops = 0;
        batch(() => {
          setReady(told);
          setState({ is: "on" });
        });
        return;
      case "pointer":
        return void setPointer(told);
      case "guarded":
        return void setGuarded(told.on);
      case "clipboard":
        return clipboard.take(told.text);
      case "ended":
        ended = told.why;
        return;
      case "pace":
        return;
    }
  }

  function take(data: ArrayBuffer) {
    const kind = new Uint8Array(data, 0, 1)[0];
    if (kind === PICTURE && data.byteLength > PICTURE_HEAD) {
      const head = new DataView(data);
      video.take(head.getUint8(1) === 1, head.getUint32(2, true), new Uint8Array(data, PICTURE_HEAD));
    } else if (kind === SOUND && lookers.has("owner")) {
      sound.take(new Int16Array(data.slice(1, 1 + ((data.byteLength - 1) & ~3))));
    }
  }

  /** Forgets the connection there was, and answers with the number of the next one. */
  function leave(): number {
    clearTimeout(again);
    clearTimeout(askingKey);
    askingKey = undefined;
    const before = socket;
    socket = undefined;
    ended = undefined;
    before?.close();
    video.reset();
    sound.rest();
    batch(() => {
      setGuarded();
      setPointer();
      setDrawn(false);
    });
    return ++turn;
  }

  function dropped(code: number, reason: string) {
    const why = ended;
    leave();
    if (code === NOT_SET_UP) return void setState({ is: "not_set_up" });
    if (code === UPDATE) return void setState({ is: "update", why: reason });
    if (why !== undefined) return void setState({ is: "ended", why });
    drops++;
    if (code === AWAY || drops > QUIET_DROPS) setState({ is: "away", why: reason || DROPPED });
    else if (state().is !== "away") setState({ is: "connecting" });
    again = window.setTimeout(() => void connect(), Math.min(FIRST_AGAIN_MS * 2 ** (drops - 1), LAST_AGAIN_MS));
  }

  async function connect() {
    begun = true;
    const mine = leave();
    try {
      const here = await measureScreen();
      if (mine !== turn) return;
      const opened = await shell.connect(`/screen/${deviceId}`);
      if (mine !== turn) return opened.close();
      socket = opened;
      started = here;
      opened.binaryType = "arraybuffer";
      const begins = () => {
        if (mine !== turn) return;
        const { from, ownScreen } = wants();
        send({ ask: "start", ...here, own_screen: ownScreen, from });
        watch();
      };
      opened.addEventListener("message", ({ data }: MessageEvent<string | ArrayBuffer>) => {
        if (mine !== turn) return;
        if (typeof data === "string") heard(JSON.parse(data) as ScreenTold);
        else take(data);
      });
      opened.addEventListener("close", ({ code, reason }) => mine === turn && dropped(code, reason));
      if (opened.readyState === WebSocket.OPEN) begins();
      else opened.addEventListener("open", begins);
    } catch (error) {
      if (mine === turn) dropped(AWAY, messageOf(error));
    }
  }

  function watch() {
    const on = lookers.size > 0;
    if (send({ ask: "watch", on }) && on) watchedFrom = { at: performance.now(), changes: video.changes() };
  }

  /** Begins anew when the window went to another screen, or was not drawn when its rate was measured. */
  async function fits() {
    const mine = turn;
    if (started === undefined || state().is !== "on") return;
    const here = await measureScreen();
    if (mine === turn && !closed && lookers.has("owner") && !isSameScreen(started, here)) open();
  }

  function open() {
    if (closed) return;
    drops = 0;
    setState({ is: "connecting" });
    void connect();
  }

  return {
    id: deviceId,
    canvas: video.canvas,
    state,
    ready,
    pointer,
    guarded,
    drawn,
    /** False while there is no connection. */
    send,
    clipboard,
    picture: video.picture,
    whole: video.whole,
    changes: video.changes,
    stillFor: video.stillFor,
    /** For how long pictures have come, in ms, and whether one has since. */
    watched: () => ({ for: performance.now() - watchedFrom.at, changed: video.changes() !== watchedFrom.changes }),
    /** Connects, also when it is being waited for or was given up. */
    open,
    /** Connects if that was not done yet, or waits for a better moment. */
    retry() {
      if (!begun || state().is === "away") open();
    },
    look(who: Looker, on: boolean) {
      if (on === lookers.has(who)) return;
      const before = lookers.size > 0;
      if (on) lookers.add(who);
      else lookers.delete(who);
      if (who === "owner" && !on) sound.rest();
      if (on && !begun) return open();
      if (before !== lookers.size > 0) watch();
      if (who === "owner" && on) void fits();
    },
    async setUp() {
      const mine = leave();
      setState({ is: "setting_up" });
      const failed = (why: string) => mine === turn && setState({ is: "not_set_up", why });
      try {
        const opened = await shell.connect(`/screen/${deviceId}/setup`);
        if (mine !== turn) return opened.close();
        socket = opened;
        opened.addEventListener("close", ({ code, reason }) => {
          if (mine !== turn) return;
          if (code === SET_UP) return open();
          leave();
          setState(code === UPDATE ? { is: "update", why: reason } : { is: "not_set_up", why: reason || DROPPED });
        });
      } catch (error) {
        failed(messageOf(error));
      }
    },
    close() {
      closed = true;
      leave();
      video.close();
      sound.close();
    },
  };
}

export type DeviceScreen = ReturnType<typeof createDeviceScreen>;
