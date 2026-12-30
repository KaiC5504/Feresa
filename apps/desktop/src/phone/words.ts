import { ago } from "../github/format";
import type { PairedPhone } from "../protocol/PairedPhone";
import type { PhoneLink } from "../protocol/PhoneLink";

const LINKS: Record<Exclude<PhoneLink, "away">, string> = {
  same_network: "Connected now, same network",
  internet: "Connected now, over the internet",
  relay: "Connected now, through a relay",
};

/** How the phone is connected, or when it last was. With the core away nobody knows whether it still is. */
export function linkWords(phone: PairedPhone, coreAway: boolean, now: number): string {
  if (phone.link !== "away" && !coreAway) return LINKS[phone.link];
  return phone.last_seen_ms === undefined
    ? `Paired ${ago(phone.paired_ms, now)}, not seen since`
    : `Last seen ${ago(phone.last_seen_ms, now)}`;
}
