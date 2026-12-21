import { type Accessor, createSignal } from "solid-js";
import type { HelloResult } from "../protocol/HelloResult";

const SEEN_KEY = "feresa.restoreSeen";
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/** "Feresa's data was missing, so it was restored from the backup made at 15:30." */
export function restoredMessage(madeMs: number, now: Date = new Date()): string {
  const made = new Date(madeMs);
  const two = (n: number) => String(n).padStart(2, "0");
  const time = `${two(made.getHours())}:${two(made.getMinutes())}`;
  const when =
    made.toDateString() === now.toDateString()
      ? `at ${time}`
      : `on ${made.getDate()} ${MONTHS[made.getMonth()]} at ${time}`;
  return `Feresa's data was missing, so it was restored from the backup made ${when}.`;
}

/**
 * Says so while the core reports it started from a backup, until dismissed. A dismissal is kept per backup,
 * so the notice does not come back with every reconnect to that core.
 */
export function createRestoredNotice(hello: Accessor<HelloResult | undefined>): {
  message: Accessor<string | undefined>;
  dismiss(): void;
} {
  const [seen, setSeen] = createSignal(localStorage.getItem(SEEN_KEY));
  const restored = () => hello()?.restored_from_ms;
  return {
    message: () => {
      const made = restored();
      return made === undefined || String(made) === seen() ? undefined : restoredMessage(made);
    },
    dismiss() {
      const made = restored();
      if (made === undefined) return;
      setSeen(String(made));
      try {
        localStorage.setItem(SEEN_KEY, String(made));
      } catch {
        // A full or blocked storage only shows the notice again next time.
      }
    },
  };
}
