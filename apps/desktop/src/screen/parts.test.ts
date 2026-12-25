import { afterEach, describe, expect, it, vi } from "vitest";
import type { ScreenAsk } from "../protocol/ScreenAsk";
import { shareClipboard } from "./clipboard";
import { codecOf, spsIn } from "./h264";
import { keysOf } from "./keys";
import { isSameScreen, rateOf } from "./measure";
import { cursorOf, edgeOf, placeIn, shownSize } from "./place";
import { createRing } from "./ring";

describe("the stream", () => {
  const sps = [0x67, 0x64, 0x00, 0x33, 0xac];
  it("says_its_codec_before_a_key_frames_picture", () => {
    const found = spsIn(new Uint8Array([0, 0, 0, 1, 0x09, 0x10, 0, 0, 0, 1, ...sps, 0, 0, 0, 1, 0x68, 1, 0, 0, 1, 0x65, 2]))!;
    expect([...found]).toEqual(sps);
    expect(codecOf(found)).toBe("avc1.640033");
    expect([...spsIn(new Uint8Array([0, 0, 1, ...sps, 0, 0, 1, 0x65]))!]).toEqual(sps);
  });
  it("without_one_before_the_picture_there_is_none", () => {
    expect(spsIn(new Uint8Array([0, 0, 1, 0x41, 9, 0, 0, 1, ...sps]))).toBeUndefined();
  });
});

describe("the sound", () => {
  const sound = (from: number, ms: number) => Int16Array.from({ length: ms * 48 * 2 }, (_, i) => from + (i >> 1));
  const play = (ring: ReturnType<typeof createRing>, frames = 128) => {
    const [left, right] = [new Float32Array(frames), new Float32Array(frames)];
    ring.pull(left, right);
    return [...left].map((sample) => Math.round(sample * 32768));
  };
  it("waits_for_a_little_then_plays_in_order", () => {
    const ring = createRing();
    ring.push(sound(1, 10));
    expect(play(ring).every((sample) => sample === 0)).toBe(true);
    ring.push(sound(481, 20));
    expect(play(ring, 3)).toEqual([1, 2, 3]);
    expect(play(ring, 3)).toEqual([4, 5, 6]);
  });
  it("drops_the_oldest_rather_than_fall_behind", () => {
    const ring = createRing();
    for (let i = 0; i < 9; i++) ring.push(sound(i * 480, 10));
    expect(ring.held()).toBe(90);
    ring.push(sound(9 * 480, 10));
    expect(ring.held()).toBe(40);
    expect(play(ring, 1)).toEqual([6 * 480]);
    ring.push(sound(0, 1_000));
    expect(ring.held()).toBe(40);
  });
  it("is_silent_when_it_runs_out_and_fills_up_again_first", () => {
    const ring = createRing();
    ring.push(sound(1, 30));
    expect(play(ring, 30 * 48 + 2).slice(-3)).toEqual([1440, 0, 0]);
    ring.push(sound(1, 10));
    expect(play(ring, 1)).toEqual([0]);
  });
});

it("the_screens_rate_is_measured_past_missed_frames", () => {
  const every = (gap: number, missed: number[] = []) => {
    let time = 0;
    return Array.from({ length: 25 }, (_, i) => (time += missed.includes(i) ? 2 * gap : gap));
  };
  expect(rateOf(every(1000 / 154.98))).toBe(155);
  expect(rateOf(every(1000 / 59.94, [3, 9]))).toBe(60);
  expect(rateOf([5])).toBeUndefined();
  const here = { width: 2560, height: 1440, hz: 155 };
  expect([isSameScreen(here, { ...here, hz: 154 }), isSameScreen(here, { ...here, hz: 60 }), isSameScreen(here, { ...here, width: 1920 })]).toEqual([true, false, false]);
});

describe("where the picture is", () => {
  const picture = { width: 2560, height: 1440 };
  const room = { width: 1280, height: 800 };
  it("fits_with_the_same_room_on_both_sides", () => {
    const shown = shownSize(picture, room, false, 1);
    expect(shown).toEqual({ width: 1280, height: 720 });
    expect(placeIn(room, shown, 640, 400)).toEqual({ x: 0.5, y: 0.5, inside: true });
    expect(placeIn(room, shown, 0, 40)).toEqual({ x: 0, y: 0, inside: true });
    expect(placeIn(room, shown, 10, 20)).toMatchObject({ y: 0, inside: false });
  });
  it("in_real_size_every_part_can_be_reached", () => {
    const shown = shownSize(picture, room, true, 1.25);
    expect(shown).toEqual({ width: 2048, height: 1152 });
    expect([edgeOf(2048, 1280, 0), edgeOf(2048, 1280, 1)].map(Math.abs)).toEqual([0, 768]);
    for (const [x, y] of [[0, 0], [1280, 800], [320, 200]] as const) {
      const at = placeIn(room, shown, x, y);
      expect(at.x).toBeCloseTo(x / 1280);
      expect(at.y).toBeCloseTo(y / 800);
    }
  });
  it("its_pointer_is_as_large_as_all_else", () => {
    expect(cursorOf({ png: "AA", x: 4, y: 10 }, 0.5)).toBe('image-set(url("data:image/png;base64,AA") 2.0000x) 2 5, default');
    expect([cursorOf(undefined, 1), cursorOf({ png: null, x: 0, y: 0 }, 1)]).toEqual(["default", "none"]);
  });
});

it("keys_are_named_as_people_say_them", () => {
  expect(keysOf("ctrl+C")).toEqual(["ControlLeft", "KeyC"]);
  expect(keysOf("Ctrl + Shift + F5")).toEqual(["ControlLeft", "ShiftLeft", "F5"]);
  expect([keysOf("ctrl++"), keysOf("+"), keysOf("win+r"), keysOf("pagedown")]).toEqual([["ControlLeft", "NumpadAdd"], ["NumpadAdd"], ["MetaLeft", "KeyR"], ["PageDown"]]);
  expect(() => keysOf("ctrl+constructor")).toThrow("no key constructor");
  expect(() => keysOf("")).toThrow("Nothing was done");
});

describe("the clipboards", () => {
  afterEach(() => vi.unstubAllGlobals());
  const share = (text: string | undefined) => {
    const here = { text };
    vi.stubGlobal("navigator", { clipboard: { writeText: async (to: string) => void (here.text = to) } });
    const sent: ScreenAsk[] = [];
    return { here, sent, clipboard: shareClipboard((ask) => sent.push(ask) > 0, async () => here.text) };
  };
  const settle = () => new Promise((done) => setTimeout(done, 0));

  it("are_one_while_the_owner_works_there", async () => {
    const { here, sent, clipboard } = share("from here");
    clipboard.focus(true);
    await settle();
    clipboard.take("from there");
    expect(here.text).toBe("from there");
    clipboard.focus(false);
    clipboard.focus(true);
    await settle();
    expect(sent).toEqual([{ ask: "clipboard", text: "from here" }]);
  });
  it("keep_what_a_password_manager_marked", async () => {
    const { sent, clipboard } = share(undefined);
    clipboard.focus(true);
    await settle();
    expect(sent).toEqual([]);
  });
  it("are_two_otherwise", async () => {
    const { here, sent, clipboard } = share("a password");
    clipboard.take("from there");
    await settle();
    expect([here.text, sent]).toEqual(["a password", []]);
  });
});
