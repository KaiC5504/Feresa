import { createRoot, createSignal, type Signal } from "solid-js";
import type { Connection } from "../client/connection";
import { onReopened } from "../client/watch";
import { type Entry, unread } from "./ProposalCard";

/** Something Claude proposed that the core keeps; `revision` goes up with every change. */
type Proposed = { id: string; revision: number };

/** What a connection's core knows of the things Claude proposed, each read the first time it is asked for. */
export function createEntries<T extends Proposed>(conn: Connection, read: (id: string) => Promise<T>) {
  const slots = new Map<string, Signal<Entry<T>>>();

  function slot(id: string): Signal<Entry<T>> {
    let found = slots.get(id);
    if (found === undefined) {
      found = createSignal<Entry<T>>({ state: "loading" });
      slots.set(id, found);
      void load(id);
    }
    return found;
  }

  function keep(value: T) {
    const [entry, setEntry] = slots.get(value.id) ?? [];
    const now = entry?.();
    // Replies and events can cross on the way; the newer version wins whichever lands last.
    if (now?.state === "ready" && now.value.revision > value.revision) return;
    setEntry?.({ state: "ready", value });
  }

  async function load(id: string) {
    try {
      keep(await read(id));
    } catch (error) {
      const [entry, setEntry] = slots.get(id)!;
      if (entry().state === "ready") return;
      setEntry(unread(error));
    }
  }

  // Changes made while the core was away, as across its restart, sent no event this window saw.
  createRoot(() =>
    onReopened(conn, () => {
      for (const id of slots.keys()) void load(id);
    }),
  );

  return {
    keep,
    /** The proposal as the core last told it. */
    entry: (id: string) => slot(id)[0](),
    /** Reads it again, showing what is known meanwhile. */
    load,
    /** Reads it again from nothing. */
    reload(id: string) {
      slot(id)[1]({ state: "loading" });
      void load(id);
    },
    async act(id: string, call: Promise<T>): Promise<T> {
      try {
        const value = await call;
        keep(value);
        return value;
      } catch (error) {
        // Decided or changed elsewhere: read what it is now, so the card stops offering it.
        void load(id);
        throw error;
      }
    },
  };
}
