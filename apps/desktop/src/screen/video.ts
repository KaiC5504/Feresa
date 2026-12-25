import { codecOf, spsIn } from "./h264";

/** The page may not be drawn for a while, as when the window is minimised; Claude still needs the picture. */
const DRAWN_WITHIN = 250;

const same = (a: Uint8Array | undefined, b: Uint8Array) => a?.length === b.length && a.every((byte, i) => byte === b[i]);

/**
 * Draws the pictures of another device's screen on a canvas of its own, always the newest one. `shown` is called for
 * each picture that is done with, `lost` when only a key frame can help.
 */
export function createVideo(on: { drawn(): void; shown(seq: number): void; lost(): void }) {
  const canvas = document.createElement("canvas");
  const context = canvas.getContext("2d", { alpha: false })!;
  let decoder: VideoDecoder | undefined;
  let sps: Uint8Array | undefined;
  let next: VideoFrame | undefined;
  let frame = 0;
  let late: number | undefined;
  let changes = 0;
  let changed = 0;

  function draw() {
    cancelAnimationFrame(frame);
    clearTimeout(late);
    late = undefined;
    if (next === undefined) return;
    const now = next;
    next = undefined;
    if (canvas.width !== now.displayWidth || canvas.height !== now.displayHeight) {
      canvas.width = now.displayWidth;
      canvas.height = now.displayHeight;
    }
    context.drawImage(now, 0, 0);
    now.close();
    changes++;
    changed = performance.now();
    on.shown(now.timestamp);
    on.drawn();
  }

  function output(decoded: VideoFrame) {
    if (next !== undefined) {
      on.shown(next.timestamp);
      next.close();
    }
    next = decoded;
    if (late !== undefined) return;
    late = window.setTimeout(draw, DRAWN_WITHIN);
    frame = requestAnimationFrame(draw);
  }

  /** The next picture it takes is a key frame. */
  function reset() {
    if (decoder !== undefined && decoder.state !== "closed") decoder.close();
    decoder = undefined;
    sps = undefined;
  }

  function configure(now: Uint8Array) {
    if (decoder?.state === "configured" && same(sps, now)) return;
    reset();
    sps = now;
    decoder = new VideoDecoder({
      output,
      error(error) {
        console.warn("a screen's picture could not be decoded", error);
        reset();
        on.lost();
      },
    });
    decoder.configure({ codec: codecOf(now), optimizeForLatency: true });
  }

  function small(most: number) {
    const scale = Math.min(1, most / Math.max(canvas.width, canvas.height));
    const to = document.createElement("canvas");
    to.width = Math.round(canvas.width * scale);
    to.height = Math.round(canvas.height * scale);
    const on = to.getContext("2d")!;
    on.imageSmoothingQuality = "high";
    on.drawImage(canvas, 0, 0, to.width, to.height);
    return to;
  }

  return {
    canvas,
    take(isKey: boolean, seq: number, data: Uint8Array) {
      const now = isKey ? spsIn(data) : undefined;
      if (now !== undefined) configure(now);
      if (decoder?.state !== "configured") return on.lost();
      decoder.decode(new EncodedVideoChunk({ type: isKey ? "key" : "delta", timestamp: seq, data }));
    },
    reset,
    /** A JPEG as a data address, its longer side at most `most`; none before the first picture. */
    picture: (most: number): string | undefined => (changes === 0 ? undefined : small(most).toDataURL("image/jpeg", 0.85)),
    /** As it is, in PNG. */
    async whole(): Promise<Uint8Array> {
      const blob = await new Promise<Blob | null>((done) => canvas.toBlob(done, "image/png"));
      if (blob === null) throw new Error("The screen gave no picture.");
      return new Uint8Array(await blob.arrayBuffer());
    },
    /** How often the picture changed. */
    changes: () => changes,
    /** For how long it has not changed, in ms; none before the first one. */
    stillFor: () => (changes === 0 ? undefined : performance.now() - changed),
    close() {
      reset();
      cancelAnimationFrame(frame);
      clearTimeout(late);
      next?.close();
      next = undefined;
    },
  };
}

export type Video = ReturnType<typeof createVideo>;
