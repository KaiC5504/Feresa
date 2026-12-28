import { type Accessor, batch, createEffect, createRoot, createSignal, on, onCleanup, type Setter } from "solid-js";
import type { Connection } from "../client/connection";
import type { FileAttachment } from "../protocol/FileAttachment";
import type { ImageInput } from "../protocol/ImageInput";
import type { Item } from "../protocol/Item";
import type { ItemBody } from "../protocol/ItemBody";
import type { Methods } from "../protocol/methods";
import type { ReadMark } from "../protocol/ReadMark";
import type { Thread } from "../protocol/Thread";
import type { ThreadEventData } from "../protocol/ThreadEventData";
import type { ThreadMeta } from "../protocol/ThreadMeta";
import type { ThreadSnapshot } from "../protocol/ThreadSnapshot";
import type { ThreadState } from "../protocol/ThreadState";
import type { ThreadStatus } from "../protocol/ThreadStatus";
import { applyEvent, isQueued } from "../protocol/reduce";
import { chatCalls, createLocals } from "./chatCalls";
import { hasRow } from "./items/shared";
import { rememberMeta, seedMeta } from "./metaCache";

const TAIL = 300;
const PAGE = 200;
/** Focus and every keystroke ask; once in this long is enough, and a later ask starts an agent the core has since let go. */
const PREWARM_GAP_MS = 5000;

export { emptyMeta } from "./metaCache";

type ItemSignal = [Accessor<Item>, Setter<Item>];

const firstMessages = new Map<string, { images: ImageInput[]; sentAt: number }>();
const SEED_KEPT_MS = 60_000;

/**
 * What the window already holds of a new chat's first message: the pictures as sent and when Send was
 * pressed, which can be well before the core, making the session first, stamped the message. The chat
 * shows them as its snapshot comes in, with no wait for the pictures and no step back in the seconds.
 */
export function seedFirstMessage(threadId: string, first: { images: ImageInput[]; sentAt: number }) {
  firstMessages.set(threadId, first);
  // A chat opened later fetches its pictures like any other, so they are not held for the window's life.
  setTimeout(() => {
    if (firstMessages.get(threadId) === first) firstMessages.delete(threadId);
  }, SEED_KEPT_MS);
}

const frame: (run: () => void) => void =
  typeof requestAnimationFrame === "function" ? (run) => requestAnimationFrame(run) : (run) => setTimeout(run, 16);

const sameIds = (a: string[], b: string[]) => a.length === b.length && a.every((id, i) => id === b[i]);

/** `initialStatus` is the chat's status as last known, shown until its snapshot arrives. */
export function createThreadStore(
  conn: Connection,
  threadId: string,
  workdir: Accessor<string | undefined> = () => undefined,
  initialStatus: ThreadStatus = "idle",
) {
  return createRoot((dispose) => {
    let state: ThreadState = { seq: 0, items: [], status: "idle", meta: seedMeta(threadId) };
    const signals = new Map<string, ItemSignal>();
    const kinds = new Map<string, ItemBody["type"]>();
    const childSignals = new Map<string, [Accessor<string[]>, Setter<string[]>]>();

    const [phase, setPhase] = createSignal<"loading" | "ready" | "failed">("loading");
    const [thread, setThread] = createSignal<Thread>();
    const [status, setStatus] = createSignal<ThreadStatus>(initialStatus);
    const [meta, setMeta] = createSignal<ThreadMeta>(state.meta);
    const [read, setRead] = createSignal<ReadMark>();
    const [ids, setIds] = createSignal<string[]>([], { equals: sameIds });
    const [queued, setQueued] = createSignal<string[]>([], { equals: sameIds });
    const [questions, setQuestions] = createSignal<string[]>([], { equals: sameIds });
    const [cards, setCards] = createSignal<string[]>([], { equals: sameIds });
    const [firstIndex, setFirstIndex] = createSignal(0);
    const [stepsBefore, setStepsBefore] = createSignal<string>();

    const images = new Map<string, Promise<ImageInput>>();
    let opening: Promise<void> | undefined;
    let held: ThreadEventData[] = [];
    let queue: ThreadEventData[] = [];
    let scheduled = false;
    let disposed = false;
    let warmedAt: number | undefined;

    function childrenSignal(parent: string) {
      let found = childSignals.get(parent);
      if (found === undefined) {
        found = createSignal<string[]>([]);
        childSignals.set(parent, found);
      }
      return found;
    }

    /** Gives `item` its signal, or fires the existing one; true when the item is new. */
    function track(item: Item): boolean {
      kinds.set(item.id, item.body.type);
      const existing = signals.get(item.id);
      if (existing !== undefined) {
        existing[1](() => item);
        return false;
      }
      signals.set(item.id, createSignal(item, { equals: false }));
      return true;
    }

    function findItem(id: string): Item | undefined {
      for (let i = state.items.length - 1; i >= 0; i--) if (state.items[i]?.id === id) return state.items[i];
      return undefined;
    }

    function listTop() {
      const top = state.items.filter((item) => item.parent_id === undefined && hasRow(item) && item.id !== stepsBefore());
      setIds(top.filter((item) => !isQueued(item)).map((item) => item.id));
      setQueued(top.filter(isQueued).map((item) => item.id));
    }

    function listQuestions() {
      const open = state.items.filter((item) => item.body.type === "question" && item.body.state === "pending");
      setQuestions(open.map((item) => item.id));
    }

    const isCard = (item: Item) => item.body.type === "issue_draft" || item.body.type === "skill_card";
    function listCards() {
      setCards(state.items.filter(isCard).map((item) => item.id));
    }

    function adopt(snapshot: ThreadSnapshot) {
      const seeded = firstMessages.get(threadId);
      firstMessages.delete(threadId);
      const at = snapshot.items.findIndex((item) => item.body.type === "user_message");
      const message = snapshot.items[at];
      if (seeded !== undefined && message?.body.type === "user_message" && message.body.images.length === seeded.images.length) {
        message.body.images.forEach((ref, i) => images.set(ref.id, Promise.resolve(seeded.images[i]!)));
        snapshot.items[at] = { ...message, at_ms: Math.min(message.at_ms, seeded.sentAt) };
      }
      state = { seq: snapshot.seq, items: snapshot.items, status: snapshot.thread.status, meta: snapshot.meta };
      const byParent = new Map<string, string[]>();
      batch(() => {
        for (const item of snapshot.items) {
          track(item);
          if (!hasRow(item)) continue;
          if (item.parent_id !== undefined) byParent.set(item.parent_id, [...(byParent.get(item.parent_id) ?? []), item.id]);
        }
        if (snapshot.steps !== undefined) track(snapshot.steps);
        setStepsBefore(snapshot.steps?.id);
        for (const [parent, signal] of childSignals) signal[1](byParent.get(parent) ?? []);
        for (const [parent, list] of byParent) childrenSignal(parent)[1](list);
        listTop();
        listQuestions();
        listCards();
        setThread(snapshot.thread);
        setRead(snapshot.thread.read);
        setStatus(snapshot.thread.status);
        setMeta(snapshot.meta);
        rememberMeta(threadId, snapshot.meta);
        setFirstIndex(snapshot.first_index);
        setPhase("ready");
      });
    }

    function reopen(): Promise<void> {
      if (opening !== undefined) return opening;
      held = [...queue, ...held];
      queue = [];
      opening = conn
        .request("thread.open", { thread_id: threadId, tail: TAIL })
        .then(
          (snapshot) => {
            if (disposed) return;
            adopt(snapshot);
            const waiting = held.filter((e) => e.seq > snapshot.seq);
            held = [];
            opening = undefined;
            for (const e of waiting) enqueue(e);
          },
          () => {
            opening = undefined;
            if (!disposed && phase() === "loading") setPhase("failed");
          },
        );
      return opening;
    }

    function enqueue(data: ThreadEventData) {
      if (opening !== undefined) {
        held.push(data);
        return;
      }
      queue.push(data);
      if (scheduled) return;
      scheduled = true;
      frame(flush);
    }

    // Everything that arrived since the last frame is applied as one update.
    function flush() {
      scheduled = false;
      if (disposed || opening !== undefined) return;
      const events = queue;
      queue = [];
      const touched = new Map<string, Item>();
      const added: Item[] = [];
      let nextStatus: ThreadStatus | undefined;
      let nextMeta: ThreadMeta | undefined;
      let broken = false;
      let reordered = false;
      for (const { seq, event } of events) {
        if (seq <= state.seq) continue;
        const result = applyEvent(state, seq, event);
        if (result !== "ok") {
          broken = true;
          break;
        }
        if (event.type === "upsert") {
          touched.set(event.item.id, event.item);
          if (!signals.has(event.item.id) && !added.some((i) => i.id === event.item.id)) added.push(event.item);
        } else if (event.type === "text_delta") {
          const item = touched.get(event.item_id) ?? findItem(event.item_id);
          if (item !== undefined) touched.set(item.id, item);
        } else if (event.type === "removed" || event.type === "moved") reordered = true;
        else if (event.type === "status") nextStatus = event.status;
        else if (event.type === "meta") nextMeta = event.meta;
      }
      batch(() => {
        for (const item of touched.values()) track(item);
        const shown = added.filter(hasRow);
        const top = shown.filter((i) => i.parent_id === undefined).map((i) => i.id);
        // A message changes place as it goes out; anything else new goes to the end.
        if (reordered || [...touched.values()].some((i) => i.body.type === "user_message")) listTop();
        else if (top.length > 0) setIds((list) => [...list, ...top]);
        if ([...touched.values()].some((i) => i.body.type === "question")) listQuestions();
        if (reordered || [...touched.values()].some(isCard)) listCards();
        for (const child of shown) {
          if (child.parent_id === undefined) continue;
          const [, set] = childrenSignal(child.parent_id);
          set((list) => [...list, child.id]);
        }
        if (nextStatus !== undefined) setStatus(nextStatus);
        if (nextStatus === "failed") warmedAt = undefined;
        if (nextMeta !== undefined) {
          setMeta(nextMeta);
          rememberMeta(threadId, nextMeta);
        }
      });
      if (broken) void reopen();
    }

    const off = conn.on("thread.event", (data) => {
      if (data.thread_id === threadId) enqueue(data);
    });

    onCleanup(
      conn.on("thread.changed", (now) => {
        if (now.id === threadId && phase() === "ready") setRead(now.read);
      }),
    );

    createEffect(
      on(conn.state, (now, before) => {
        if (now === "open" && before !== undefined && before !== "open") {
          warmedAt = undefined;
          void reopen();
        }
      }),
    );

    void reopen();

    let loadingOlder: Promise<number> | undefined;
    function loadOlder(): Promise<number> {
      const first = firstIndex();
      if (first <= 0 || opening !== undefined) return Promise.resolve(0);
      loadingOlder ??= conn
        .request("thread.items", { thread_id: threadId, start: Math.max(0, first - PAGE), limit: Math.min(PAGE, first) })
        .then((older) => {
          if (disposed || firstIndex() !== first) return 0;
          // One that changed since the chat was opened is there already, as it is now.
          const changed = new Map(state.items.map((item) => [item.id, item]));
          older = older.map((item) => changed.get(item.id) ?? item);
          const ids = new Set(older.map((item) => item.id));
          state.items = [...older, ...state.items.filter((item) => !ids.has(item.id))];
          const top: string[] = [];
          const byParent = new Map<string, string[]>();
          for (const item of older) {
            if (!hasRow(item)) continue;
            if (item.parent_id === undefined) top.push(item.id);
            else byParent.set(item.parent_id, [...(byParent.get(item.parent_id) ?? []), item.id]);
          }
          batch(() => {
            for (const item of older) track(item);
            if (older.some((item) => item.id === stepsBefore())) setStepsBefore(undefined);
            for (const [parent, list] of byParent) childrenSignal(parent)[1]((now) => [...list, ...now]);
            listTop();
            listCards();
            setFirstIndex(first - older.length);
          });
          return top.length;
        })
        .finally(() => {
          loadingOlder = undefined;
        });
      return loadingOlder;
    }

    async function reach(id: string): Promise<boolean> {
      // Not by its signal, which outlives a reopening that left the item out.
      while (findItem(id) === undefined) {
        if (opening !== undefined) await opening;
        else if (disposed || firstIndex() <= 0) return false;
        else await loadOlder();
      }
      return true;
    }

    const missing: Accessor<Item> = () => {
      throw new Error("no such item");
    };

    function image(id: string) {
      let found = images.get(id);
      if (found === undefined) {
        found = conn.request("image.get", { thread_id: threadId, image_id: id });
        found.catch(() => images.delete(id));
        images.set(id, found);
      }
      return found;
    }

    const ask = <M extends keyof Methods>(method: M, params: Omit<Methods[M]["params"], "thread_id">): Promise<void> =>
      conn.request(method, { thread_id: threadId, ...params } as Methods[M]["params"]).then(() => undefined);

    return {
      phase,
      thread,
      status,
      meta,
      running: () => !["idle", "failed"].includes(status()),
      /** How far the owner has read the chat, here or anywhere else; undefined where that is not kept. */
      read,
      // One that is lost is shown as new again, and read again then.
      markRead: (read: ReadMark) => void conn.request("thread.read", { thread_id: threadId, read }).catch(() => {}),
      /** The session's folder, which the chat's steps show their paths from. */
      workdir,
      /** Top-level item ids in thread order, without the queued messages; an item's own updates do not change it. */
      ids,
      /** The last list of steps, while it stands before the items loaded so far. */
      stepsBefore,
      /** The messages that wait for a turn of their own, in the order they go out. */
      queued,
      /** The questions waiting for an answer, a subagent's too, oldest first. */
      questions,
      /** The drafted issues and proposed skills loaded so far, an agent's too, oldest first. */
      cards,
      /** The item's own signal: it fires for that item's updates and no other's. */
      item: (id: string) => signals.get(id)?.[0] ?? missing,
      /** Item kind, read without subscribing to the item's updates. */
      kindOf: (id: string) => kinds.get(id),
      children: (id: string) => childrenSignal(id)[0],
      local: createLocals(),
      image,
      searchFiles: (query: string) => {
        const session = thread()?.session_id;
        if (session === undefined) return Promise.resolve([]);
        return conn.request("files.search", { session_id: session, query, limit: 20 });
      },
      hasOlder: () => firstIndex() > 0,
      loadOlder,
      /** Loads older items until this one, and so all that came after it, is in; false when the chat does not have it. */
      reach,
      reopen,
      /** `attachments` are already in `text` as `@` references; the message shows them as chips. */
      send: (text: string, images: ImageInput[], mentions: string[], attachments: FileAttachment[] = []) =>
        ask("thread.send", { text, images, mentions, attachments: attachments.length > 0 ? attachments : undefined }),
      ...chatCalls(ask),
      /** Asks the core to start the agent ahead of a message; at most once in five seconds, sooner after the thread fails or the connection returns. */
      prewarm: () => {
        const now = Date.now();
        if (warmedAt !== undefined && now - warmedAt < PREWARM_GAP_MS) return;
        warmedAt = now;
        conn.request("thread.prewarm", { thread_id: threadId }).catch(() => {});
      },
      /** What taking the chat back to before one of the owner's messages would do. */
      rewindCheck: (itemId: string) => conn.request("thread.rewind_check", { thread_id: threadId, item_id: itemId }),
      /** `losing` are the files with changes of the owner's own that they were told of. */
      rewind: (itemId: string, files: boolean, losing: string[]) =>
        ask("thread.rewind", { item_id: itemId, files, losing }),
      /** Until the next message is sent. */
      rewindUndo: () => ask("thread.rewind_undo", {}),
      forkCheck: (itemId: string) => conn.request("thread.fork_check", { thread_id: threadId, item_id: itemId }),
      dispose: () => {
        disposed = true;
        off();
        // Otherwise the core keeps streaming this thread's events to a view that is gone.
        conn.request("thread.close", { thread_id: threadId }).catch(() => {});
        dispose();
      },
    };
  });
}

export type ThreadStore = ReturnType<typeof createThreadStore>;
