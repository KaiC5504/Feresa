import { createRing } from "./ring";

// What a worklet has around it, which the page's own types leave out.
declare class AudioWorkletProcessor {
  readonly port: MessagePort;
}
declare function registerProcessor(name: string, processor: new () => AudioWorkletProcessor): void;

registerProcessor(
  "screen-sound",
  class extends AudioWorkletProcessor {
    private readonly ring = createRing();

    constructor() {
      super();
      this.port.onmessage = ({ data }: MessageEvent<Int16Array | null>) => (data === null ? this.ring.clear() : this.ring.push(data));
    }

    process(_: Float32Array[][], [output]: Float32Array[][]) {
      const [left, right] = output!;
      if (left !== undefined && right !== undefined) this.ring.pull(left, right);
      return true;
    }
  },
);
