import { type Accessor, createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import type { ItemBody } from "../protocol/ItemBody";
import type { ThreadStatus } from "../protocol/ThreadStatus";
import { running } from "./runs";
import type { ThreadStore } from "./threadStore";

/**
 * How long the end of a turn stays still before the waiting row comes back, so a quick hand-off, such as
 * Claude's text into the command it leads to, never blinks it.
 */
export const STILL_MS = 1000;

const UNDER_WAY = new Set<ThreadStatus>(["starting", "running", "resuming"]);

function moving(body: ItemBody): boolean {
  return body.type === "assistant_text" ? body.streaming : running(body) !== undefined;
}

/**
 * Whether the agent's turn is under way and nothing of it moves on screen: nothing since the owner's last
 * sent message streams or runs. A queued message is still part of the turn, so the walk goes past it; it
 * goes past the last row too, because a step allowed by an approval runs above the approval's card.
 */
function stillTurn(store: ThreadStore): boolean {
  if (!UNDER_WAY.has(store.status())) return false;
  const ids = store.ids();
  for (let i = ids.length - 1; i >= 0; i--) {
    const body = store.item(ids[i]!)().body;
    if (body.type === "user_message") {
      if (body.queued) continue;
      return true;
    }
    if (moving(body)) return false;
  }
  return true;
}

/**
 * When the waiting row shows, as the time its seconds count from. It shows at once for a message just
 * sent, counting from it, and when a chat opens on a still turn; otherwise once the end of the chat has
 * been still for `STILL_MS`, counting from when it went still. Anything new at the end hides it again.
 * `compacting` is the compaction under way, whose own card stands in for it.
 */
export function createWaiting(store: ThreadStore, compacting: Accessor<unknown>): Accessor<number | undefined> {
  const still = createMemo(() => store.phase() === "ready" && compacting() === undefined && stillTurn(store));
  // The end of the chat, passing over queued messages as part of the turn. Older history loading in
  // at the top changes the list but not its end.
  const last = createMemo(() => {
    const ids = store.ids();
    for (let i = ids.length - 1; i >= 0; i--) {
      const body = store.item(ids[i]!)().body;
      if (body.type !== "user_message" || !body.queued) return ids[i];
    }
    return undefined;
  });
  const sentAt = createMemo(() => {
    const id = last();
    const item = id === undefined ? undefined : store.item(id)();
    return item?.body.type === "user_message" ? item.at_ms : undefined;
  });
  const [since, setSince] = createSignal<number>();
  let opening = true;
  createEffect(() => {
    // A new row at the end starts the stillness over.
    last();
    const ready = still();
    const sent = sentAt();
    const opened = opening;
    if (store.phase() === "ready") opening = false;
    if (!ready) return setSince(undefined);
    const now = Date.now();
    if (sent !== undefined) return setSince(Math.min(sent, now));
    if (opened) return setSince(now);
    setSince(undefined);
    const timer = setTimeout(() => setSince(now), STILL_MS);
    onCleanup(() => clearTimeout(timer));
  });
  return since;
}
