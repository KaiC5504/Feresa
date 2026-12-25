import worklet from "./sound.worklet.ts?worker&url";

/** Plays what another device sounds like. Nothing is set up before there is something to hear. */
export function createSound() {
  let context: AudioContext | undefined;
  let player: Promise<AudioWorkletNode | undefined> | undefined;

  async function begin(on: AudioContext) {
    try {
      await on.audioWorklet.addModule(worklet);
      const node = new AudioWorkletNode(on, "screen-sound", { numberOfInputs: 0, outputChannelCount: [2] });
      node.connect(on.destination);
      return node;
    } catch (error) {
      console.warn("a screen's sound cannot play", error);
      return undefined;
    }
  }

  return {
    take(samples: Int16Array<ArrayBuffer>) {
      context ??= new AudioContext({ sampleRate: 48_000, latencyHint: "interactive" });
      if (context.state === "suspended") void context.resume();
      player ??= begin(context);
      void player.then((node) => node?.port.postMessage(samples, [samples.buffer]));
    },
    /** Nobody listens; the next sound begins anew. */
    rest() {
      if (context === undefined) return;
      void player?.then((node) => node?.port.postMessage(null));
      void context.suspend();
    },
    close() {
      void context?.close();
      context = undefined;
      player = undefined;
    },
  };
}
