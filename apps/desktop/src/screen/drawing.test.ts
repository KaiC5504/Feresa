import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { createScreen } from "../simulator/screen";
import { createVideo } from "./video";

type Told = { output(frame: VideoFrame): void; error(error: Error): void };

class Decoder {
  static all: Decoder[] = [];
  state = "unconfigured";
  config?: VideoDecoderConfig;
  chunks: { type: string; timestamp: number }[] = [];
  constructor(readonly on: Told) {
    Decoder.all.push(this);
  }
  configure(config: VideoDecoderConfig) {
    this.config = config;
    this.state = "configured";
  }
  decode(chunk: { type: string; timestamp: number }) {
    this.chunks.push({ type: chunk.type, timestamp: chunk.timestamp });
  }
  close() {
    this.state = "closed";
  }
}

const frame = (width: number, height: number, timestamp = 0) =>
  ({ displayWidth: width, displayHeight: height, timestamp, close: vi.fn() }) as unknown as VideoFrame & { close: ReturnType<typeof vi.fn> };
/** What was done on any canvas, in order. */
let drawn: unknown[][] = [];
let paint: (() => void) | undefined;

beforeEach(() => {
  Decoder.all = [];
  drawn = [];
  paint = undefined;
  vi.stubGlobal("VideoDecoder", Decoder);
  vi.stubGlobal("EncodedVideoChunk", function (this: object, init: object) {
    Object.assign(this, init);
  });
  vi.stubGlobal("requestAnimationFrame", (draw: () => void) => {
    paint = draw;
    return 1;
  });
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(function (this: HTMLCanvasElement) {
    return {
      drawImage: (_: unknown, ...at: number[]) => drawn.push(["draw", `${this.width}x${this.height}`, ...at]),
      translate: (...by: number[]) => drawn.push(["translate", ...by]),
      rotate: (by: number) => drawn.push(["rotate", by]),
    } as never;
  });
  vi.spyOn(HTMLCanvasElement.prototype, "toDataURL").mockImplementation(function (this: HTMLCanvasElement, type, quality) {
    return `${type} ${this.width}x${this.height} ${quality}`;
  });
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

it("draws a simulator's frames, from a key frame on", () => {
  const canvas = document.createElement("canvas");
  const on = { first: vi.fn(), lost: vi.fn() };
  const screen = createScreen(canvas, on);
  const record = new Uint8Array([1, 0x64, 0x00, 0x2a, 9]);
  const data = new Uint8Array([1]);
  screen.take({ kind: "key", data } as never);
  expect(Decoder.all).toEqual([]);

  screen.take({ kind: "config", data: record } as never);
  const [decoder] = Decoder.all;
  expect(decoder!.config).toEqual({ codec: "avc1.64002a", description: record, optimizeForLatency: true });
  screen.take({ kind: "delta", data } as never);
  screen.take({ kind: "key", data } as never);
  screen.take({ kind: "delta", data } as never);
  expect(decoder!.chunks).toEqual([{ type: "key", timestamp: 0 }, { type: "delta", timestamp: 1 }]);

  expect([screen.picture(false), screen.changes(), screen.stillFor()]).toEqual([undefined, 0, undefined]);
  const now = frame(300, 200);
  decoder!.on.output(now);
  decoder!.on.output(frame(300, 200));
  expect([canvas.width, canvas.height, on.first.mock.calls.length, screen.changes()]).toEqual([300, 200, 1, 2]);
  expect(now.close).toHaveBeenCalledOnce();
  expect(screen.stillFor()).toBeGreaterThanOrEqual(0);

  expect(screen.picture(false)).toBe("image/jpeg 300x200 0.85");
  expect(screen.picture(false, 150)).toBe("image/jpeg 150x100 0.85");
  drawn = [];
  expect(screen.picture(true, 100)).toBe("image/jpeg 100x150 0.85");
  expect(drawn).toEqual([["translate", 0, 150], ["rotate", -Math.PI / 2], ["draw", "100x150", 0, 0, 150, 100]]);

  screen.take({ kind: "config", data: record.slice() } as never);
  expect(Decoder.all).toHaveLength(1);
  screen.take({ kind: "config", data: new Uint8Array([1, 0x42, 0xe0, 0x1e]) } as never);
  expect([decoder!.state, Decoder.all[1]!.config!.codec]).toEqual(["closed", "avc1.42e01e"]);
  Decoder.all[1]!.on.error(new Error("bad"));
  expect(on.lost).toHaveBeenCalledOnce();
  screen.take({ kind: "config", data: new Uint8Array([1, 0x42, 0xe0, 0x1e]) } as never);
  expect(Decoder.all).toHaveLength(3);
  screen.close();
  expect(Decoder.all[2]!.state).toBe("closed");
});

it("draws the newest picture of another device's screen", () => {
  const on = { drawn: vi.fn(), shown: vi.fn(), lost: vi.fn() };
  const video = createVideo(on);
  const key = new Uint8Array([0, 0, 1, 0x67, 0x64, 0x00, 0x2a, 0, 0, 1, 0x65, 1]);
  video.take(false, 1, new Uint8Array([0, 0, 1, 0x41]));
  expect([on.lost.mock.calls.length, Decoder.all.length]).toEqual([1, 0]);

  video.take(true, 2, key);
  video.take(true, 3, key.slice());
  expect(Decoder.all).toHaveLength(1);
  const [decoder] = Decoder.all;
  expect(decoder!.config).toEqual({ codec: "avc1.64002a", optimizeForLatency: true });
  expect(decoder!.chunks).toEqual([{ type: "key", timestamp: 2 }, { type: "key", timestamp: 3 }]);

  expect([video.picture(100), video.changes(), video.stillFor()]).toEqual([undefined, 0, undefined]);
  const [old, now] = [frame(200, 400, 2), frame(200, 400, 3)];
  decoder!.on.output(old);
  decoder!.on.output(now);
  expect([on.shown.mock.calls, video.changes()]).toEqual([[[2]], 0]);
  paint!();
  expect([on.shown.mock.calls, on.drawn.mock.calls.length, video.changes()]).toEqual([[[2], [3]], 1, 1]);
  expect([old.close, now.close].map((close) => close.mock.calls.length)).toEqual([1, 1]);
  expect([video.canvas.width, video.canvas.height]).toEqual([200, 400]);
  expect(video.stillFor()).toBeGreaterThanOrEqual(0);

  drawn = [];
  expect(video.picture(100)).toBe("image/jpeg 50x100 0.85");
  expect(video.picture(1000)).toBe("image/jpeg 200x400 0.85");
  expect(drawn).toEqual([["draw", "50x100", 0, 0, 50, 100], ["draw", "200x400", 0, 0, 200, 400]]);

  vi.spyOn(console, "warn").mockImplementation(() => {});
  decoder!.on.error(new Error("bad"));
  expect([decoder!.state, on.lost.mock.calls.length]).toEqual(["closed", 2]);
  video.close();
});
