import type { MacProgram } from "../protocol/MacProgram";

/** One of the Mac's simulators. */
export type Simulator = {
  udid: string;
  name: string;
  /** Such as "iOS 27.2". */
  system: string;
  pad: boolean;
  /** Running already, whoever started it. */
  on: boolean;
};

/** What a start is at. The Mac makes Feresa's program for it on the first one. */
export type SimulatorStep = "reaching" | "making" | "starting";

export type SimulatorState =
  | { udid: string; state: "starting"; step: SimulatorStep }
  | { udid: string; state: "running" }
  /** `why` is there when nobody asked for it. Without `isShut` it may only be out of reach, and run on. */
  | { udid: string; state: "off"; why?: string; isShut?: true };

/** `config` is an avcC record, which comes before a key frame; both kinds of frame are in AVCC form. */
export type SimulatorPart = {
  udid: string;
  kind: "size" | "config" | "key" | "delta";
  data: Uint8Array;
};

/** Places are parts of the upright screen, from its top left corner. */
export type SimulatorOrder =
  | { do: "touch"; phase: "down" | "move" | "up"; x: number; y: number; edge?: number }
  /** A key by its number on a USB keyboard. */
  | { do: "key"; usage: number; down: boolean }
  | { do: "button"; button: number; down: boolean }
  /** A `UIDeviceOrientation`. */
  | { do: "turn"; to: number };

/** The iOS simulators of the Mac at `ssh mac`. */
export interface SimulatorShell {
  list(): Promise<Simulator[]>;
  /**
   * Shows its screen, starting it when it is off; what comes of that is told by `onState`. For `claude` its picture goes
   * on out of view.
   */
  show(udid: string, claude?: boolean): Promise<void>;
  /** Out of view, or no longer used by `claude`: with neither, it runs on for a while without its picture being sent. */
  rest(udid: string, claude?: boolean): Promise<void>;
  /**
   * Claude has finished with it: whoever started it, it is shut down in five minutes, unless something uses it then or
   * this is taken back.
   */
  finish(udid: string, isFinished: boolean): Promise<void>;
  /** Shuts it down if Feresa started it, once no command uses it any more. */
  leave(udid: string): Promise<void>;
  /** All the connections to the Mac that sessions' commands have now, by this PC's port. */
  watch(ports: number[]): Promise<void>;
  /** Puts text on its clipboard. */
  copy(udid: string, text: string): Promise<void>;
  /** Shuts it down, whoever started it. */
  shut(udid: string): Promise<void>;
  order(udid: string, order: SimulatorOrder): Promise<void>;
  /** A full-size picture of the screen in the Downloads folder; answers the file's name. */
  save(udid: string, name: string): Promise<string>;
  onState(handler: (state: SimulatorState) => void): () => void;
  /** A watched connection began to use this simulator, which runs. */
  onUsed(handler: (used: { port: number; udid: string }) => void): () => void;
  /** Closed on the Mac, as it was started there while commands were connected and never may run there. */
  onClosed(handler: (closed: { what: MacProgram }) => void): () => void;
  onPart(handler: (part: SimulatorPart) => void): () => void;
}
