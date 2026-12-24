import type { SimulatorPart } from "./shell";

const same = (a: Uint8Array | undefined, b: Uint8Array) => a?.length === b.length && a.every((byte, i) => byte === b[i]);

export type Screen = ReturnType<typeof createScreen>;

/** Draws a simulator's frames on `canvas`. `onLost` asks for a new key frame. */
export function createScreen(canvas: HTMLCanvasElement, on: { first(): void; lost(): void }) {
  const context = canvas.getContext("2d")!;
  let decoder: VideoDecoder | undefined;
  let config: Uint8Array | undefined;
  let frames = 0;
  let drawn = false;
  let changes = 0;
  let changed = 0;

  function draw(frame: VideoFrame) {
    if (canvas.width !== frame.displayWidth || canvas.height !== frame.displayHeight) {
      canvas.width = frame.displayWidth;
      canvas.height = frame.displayHeight;
    }
    context.drawImage(frame, 0, 0);
    frame.close();
    changes++;
    changed = performance.now();
    if (!drawn) on.first();
    drawn = true;
  }

  function configure(record: Uint8Array) {
    if (decoder?.state === "configured" && same(config, record)) return;
    if (decoder !== undefined && decoder.state !== "closed") decoder.close();
    config = record;
    decoder = new VideoDecoder({
      output: draw,
      error() {
        config = undefined;
        on.lost();
      },
    });
    // Profile, constraints and level, which the record begins with after its version.
    const codec = `avc1.${[...record.subarray(1, 4)].map((byte) => byte.toString(16).padStart(2, "0")).join("")}`;
    decoder.configure({ codec, description: record, optimizeForLatency: true });
    frames = 0;
  }

  return {
    take({ kind, data }: SimulatorPart) {
      if (kind === "config") return configure(data);
      if (kind === "size" || decoder?.state !== "configured" || (kind === "delta" && frames === 0)) return;
      decoder.decode(new EncodedVideoChunk({ type: kind, timestamp: frames++, data }));
    },
    /** A JPEG as a data address, `turned` a quarter to the left or not; none before the first frame. */
    picture(turned: boolean, most = Infinity): string | undefined {
      if (!drawn) return undefined;
      const scale = Math.min(1, most / (turned ? canvas.height : canvas.width));
      const width = Math.round(canvas.width * scale);
      const height = Math.round(canvas.height * scale);
      const small = document.createElement("canvas");
      small.width = turned ? height : width;
      small.height = turned ? width : height;
      const on = small.getContext("2d")!;
      on.imageSmoothingQuality = "high";
      if (turned) {
        on.translate(0, width);
        on.rotate(-Math.PI / 2);
      }
      on.drawImage(canvas, 0, 0, width, height);
      return small.toDataURL("image/jpeg", 0.85);
    },
    /** How often the picture changed. */
    changes: () => changes,
    /** For how long it has not changed, in ms; none before the first frame. */
    stillFor: () => (drawn ? performance.now() - changed : undefined),
    close() {
      if (decoder !== undefined && decoder.state !== "closed") decoder.close();
    },
  };
}
