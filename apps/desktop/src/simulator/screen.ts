import { createDrawing } from "../screen/drawing";
import { codecOf, isSameData } from "../screen/h264";
import type { SimulatorPart } from "./shell";

export type Screen = ReturnType<typeof createScreen>;

/** Draws a simulator's frames on `canvas`. `onLost` asks for a new key frame. */
export function createScreen(canvas: HTMLCanvasElement, on: { first(): void; lost(): void }) {
  const drawing = createDrawing(canvas, canvas.getContext("2d")!);
  let decoder: VideoDecoder | undefined;
  let config: Uint8Array | undefined;
  let frames = 0;

  function draw(frame: VideoFrame) {
    drawing.draw(frame);
    if (drawing.changes() === 1) on.first();
  }

  function configure(record: Uint8Array) {
    if (decoder?.state === "configured" && isSameData(config, record)) return;
    if (decoder !== undefined && decoder.state !== "closed") decoder.close();
    config = record;
    decoder = new VideoDecoder({
      output: draw,
      error() {
        config = undefined;
        on.lost();
      },
    });
    decoder.configure({ codec: codecOf(record), description: record, optimizeForLatency: true });
    frames = 0;
  }

  return {
    take({ kind, data }: SimulatorPart) {
      if (kind === "config") return configure(data);
      if (kind === "size" || decoder?.state !== "configured" || (kind === "delta" && frames === 0)) return;
      decoder.decode(new EncodedVideoChunk({ type: kind, timestamp: frames++, data }));
    },
    picture: (turned: boolean, most = Infinity) =>
      drawing.picture(Math.min(1, most / (turned ? canvas.height : canvas.width)), turned),
    changes: drawing.changes,
    stillFor: drawing.stillFor,
    close() {
      if (decoder !== undefined && decoder.state !== "closed") decoder.close();
    },
  };
}
