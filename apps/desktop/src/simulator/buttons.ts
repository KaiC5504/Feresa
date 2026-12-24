import type { SimulatorOrder } from "./shell";

const HOME = 0;
const LOCK = 1;
const PRESS_MS = 60;
/** iOS takes a second press this soon after the first as the way to the app switcher. */
const TWICE_MS = 120;

export const later = (ms: number) => new Promise<void>((done) => setTimeout(done, ms));

/** The phone's own buttons. */
export function createButtons(send: (order: SimulatorOrder) => void) {
  async function press(button: number) {
    send({ do: "button", button, down: true });
    await later(PRESS_MS);
    send({ do: "button", button, down: false });
  }
  return {
    home: () => press(HOME),
    lock: () => press(LOCK),
    async switcher() {
      await press(HOME);
      await later(TWICE_MS);
      await press(HOME);
    },
  };
}
