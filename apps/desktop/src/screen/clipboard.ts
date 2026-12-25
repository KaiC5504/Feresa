import type { ScreenAsk } from "../protocol/ScreenAsk";

const MOST = 500_000;
/** What is copied there comes a moment later, when the owner may be on their way to paste it already. */
const COMES_WITHIN = 1_000;

/** Makes one of this device's clipboard and the other's, for as long as the owner works there. Only text goes over. */
export function shareClipboard(send: (ask: ScreenAsk) => boolean, copied: () => Promise<string | undefined>) {
  /** What both have, as far as is known here. */
  let both: string | undefined;
  let here = false;
  let left = -Infinity;

  async function give() {
    // Refused while another program has the clipboard open; the next look finds it.
    const text = await copied().catch(() => undefined);
    if (!here || !text || text === both || text.length > MOST) return;
    if (send({ ask: "clipboard", text })) both = text;
  }

  return {
    /** Whether the owner works there now; said again once it is reached. */
    focus(now: boolean) {
      if (here && !now) left = performance.now();
      here = now;
      if (now) void give();
    },
    take(text: string) {
      if (!here && performance.now() - left > COMES_WITHIN) return;
      both = text;
      void navigator.clipboard?.writeText(text).catch(() => {});
    },
  };
}
