import { type Accessor, batch, createEffect, createRoot, createSignal, on, onCleanup, type Setter } from "solid-js";
import type { Connection } from "../client/connection";
import type { Decision } from "../protocol/Decision";
import type { FileAttachment } from "../protocol/FileAttachment";
import type { ForkCheck } from "../protocol/ForkCheck";
import type { ImageInput } from "../protocol/ImageInput";
import type { Item } from "../protocol/Item";
import type { ItemBody } from "../protocol/ItemBody";
import type { ReadMark } from "../protocol/ReadMark";
import type { RewindCheck } from "../protocol/RewindCheck";
import type { Thread } from "../protocol/Thread";
import type { ThreadEventData } from "../protocol/ThreadEventData";
import type { ThreadMeta } from "../protocol/ThreadMeta";
import type { ThreadSnapshot } from "../protocol/ThreadSnapshot";
import type { ThreadState } from "../protocol/ThreadState";
import type { ThreadStatus } from "../protocol/ThreadStatus";
import { applyEvent, isQueued } from "../protocol/reduce";
import { hasRow } from "./items/shared";
import { rememberMeta, rememberPick, seedMeta } from "./metaCache";

const TAIL = 300;
const PAGE = 200;
/** Focus and every keystroke ask; once in this long is enough, and a later ask starts an agent the core has since let go. */
const PREWARM_GAP_MS = 5000;

export { emptyMeta } from "./metaCache";

export type ThreadStore = {
  phase: Accessor<"loading" | "ready" | "failed">;
  thread: Accessor<Thread | undefined>;
  status: Accessor<ThreadStatus>;
  meta: Accessor<ThreadMeta>;
  running: Accessor<boolean>;
  /** How far the owner has read the chat, here or anywhere else; undefined where that is not kept. */
  read: Accessor<ReadMark | undefined>;
  markRead(read: ReadMark): void;
  /** The session's folder, which the chat's steps show their paths from. */
  workdir: Accessor<string | undefined>;
  /** Top-level item ids in thread order, without the queued messages; an item's own updates do not change it. */
  ids: Accessor<string[]>;
  /** The last list of steps, while it stands before the items loaded so far. */
  stepsBefore: Accessor<string | undefined>;
  /** The messages that wait for a turn of their own, in the order they go out. */
  queued: Accessor<string[]>;
  /** The questions waiting for an answer, a subagent's too, oldest first. */
  questions: Accessor<string[]>;
  /** The drafted issues and proposed skills loaded so far, an agent's too, oldest first. */
  cards: Accessor<string[]>;
  /** The item's own signal: it fires for that item's updates and no other's. */
  item(id: string): Accessor<Item>;
  /** Item kind, read without subscribing to the item's updates. */
  kindOf(id: string): ItemBody["type"] | undefined;
  children(id: string): Accessor<string[]>;
  /** View state of an item, such as an open fold or a typed answer, that outlives its row leaving the window. */
  local<T>(itemId: string, key: string, initial: T): [Accessor<T>, Setter<T>];
  image(id: string): Promise<ImageInput>;
  searchFiles(query: string): Promise<string[]>;
  hasOlder: Accessor<boolean>;
  loadOlder(): Promise<number>;
  /** Loads older items until this one, and so all that came after it, is in; false when the chat does not have it. */
  reach(id: string): Promise<boolean>;
  reopen(): Promise<void>;
  /** `attachments` are already in `text` as `@` references; the message shows them as chips. */
  send(text: string, images: ImageInput[], mentions: string[], attachments?: FileAttachment[]): Promise<void>;
  stop(): Promise<void>;
  /** Gets a queued message to the agent at once, ahead of the others; nothing the agent is at is stopped. */
  sendNow(itemId: string): Promise<void>;
  /** While held, a queued message is open in the message box and does not go out. */
  queueHold(itemId: string, hold: boolean): Promise<void>;
  queueRemove(itemId: string): Promise<void>;
  /** Puts a queued message in front of another one, or last. */
  queueMove(itemId: string, before?: string): Promise<void>;
  /** Changes a queued message and lets go of it. */
  queueEdit(itemId: string, message: Message): Promise<void>;
  /** Stops one task of the meta's `background_tasks`; the turn and the other tasks carry on. */
  stopTask(taskId: string): Promise<void>;
  /** Asks the core to start the agent ahead of a message; at most once in five seconds, sooner after the thread fails or the connection returns. */
  prewarm(): void;
  /** For a failed thread: carries on the turn it gave up on, or starts its agent again and sends the message it never got. */
  retry(): Promise<void>;
  /** What taking the chat back to before one of the owner's messages would do. */
  rewindCheck(itemId: string): Promise<RewindCheck>;
  /** `losing` are the files with changes of the owner's own that they were told of. */
  rewind(itemId: string, files: boolean, losing: string[]): Promise<void>;
  /** Until the next message is sent. */
  rewindUndo(): Promise<void>;
  forkCheck(itemId: string): Promise<ForkCheck>;
  answerApproval(itemId: string, decision: Decision): Promise<void>;
  answerQuestion(itemId: string, answers: string[][]): Promise<void>;
  answerPlan(itemId: string, approve: boolean, feedback?: string): Promise<void>;
  setModel(model: string, effort?: string): Promise<void>;
  setMode(mode: string): Promise<void>;
  dispose(): void;
};

/** `attachments` are already in `text`, as for a message sent. */
export type Message = { text: string; images: ImageInput[]; mentions: string[]; attachments: FileAttachment[] };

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
): ThreadStore {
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

    const done = (request: Promise<unknown>) => request.then(() => undefined);

    const locals = new Map<string, [Accessor<unknown>, Setter<unknown>]>();
    function local<T>(itemId: string, key: string, initial: T): [Accessor<T>, Setter<T>] {
      const name = `${itemId}\n${key}`;
      let found = locals.get(name);
      if (found === undefined) {
        found = createSignal<unknown>(initial) as [Accessor<unknown>, Setter<unknown>];
        locals.set(name, found);
      }
      return found as unknown as [Accessor<T>, Setter<T>];
    }

    return {
      phase,
      thread,
      status,
      meta,
      running: () => !["idle", "failed"].includes(status()),
      read,
      // One that is lost is shown as new again, and read again then.
      markRead: (read) => void conn.request("thread.read", { thread_id: threadId, read }).catch(() => {}),
      workdir,
      ids,
      stepsBefore,
      queued,
      questions,
      cards,
      item: (id) => signals.get(id)?.[0] ?? missing,
      kindOf: (id) => kinds.get(id),
      children: (id) => childrenSignal(id)[0],
      local,
      image,
      searchFiles: (query) => {
        const session = thread()?.session_id;
        if (session === undefined) return Promise.resolve([]);
        return conn.request("files.search", { session_id: session, query, limit: 20 });
      },
      hasOlder: () => firstIndex() > 0,
      loadOlder,
      reach,
      reopen,
      send: (text, images, mentions, attachments = []) =>
        done(
          conn.request("thread.send", {
            thread_id: threadId,
            text,
            images,
            mentions,
            ...(attachments.length > 0 ? { attachments } : {}),
          }),
        ),
      stop: () => done(conn.request("thread.stop", { thread_id: threadId })),
      sendNow: (itemId) => done(conn.request("thread.send_now", { thread_id: threadId, item_id: itemId })),
      queueHold: (itemId, hold) =>
        done(conn.request("thread.queue_hold", { thread_id: threadId, item_id: itemId, hold })),
      queueRemove: (itemId) => done(conn.request("thread.queue_remove", { thread_id: threadId, item_id: itemId })),
      queueMove: (itemId, before) =>
        done(
          conn.request("thread.queue_move", {
            thread_id: threadId,
            item_id: itemId,
            ...(before === undefined ? {} : { before }),
          }),
        ),
      queueEdit: (itemId, message) =>
        done(conn.request("thread.queue_edit", { thread_id: threadId, item_id: itemId, ...message })),
      stopTask: (taskId) => done(conn.request("thread.stop_task", { thread_id: threadId, task_id: taskId })),
      prewarm: () => {
        const now = Date.now();
        if (warmedAt !== undefined && now - warmedAt < PREWARM_GAP_MS) return;
        warmedAt = now;
        conn.request("thread.prewarm", { thread_id: threadId }).catch(() => {});
      },
      retry: () => done(conn.request("thread.retry", { thread_id: threadId })),
      rewindCheck: (itemId) => conn.request("thread.rewind_check", { thread_id: threadId, item_id: itemId }),
      rewind: (itemId, files, losing) =>
        done(conn.request("thread.rewind", { thread_id: threadId, item_id: itemId, files, losing })),
      rewindUndo: () => done(conn.request("thread.rewind_undo", { thread_id: threadId })),
      forkCheck: (itemId) => conn.request("thread.fork_check", { thread_id: threadId, item_id: itemId }),
      answerApproval: (itemId, decision) =>
        done(conn.request("thread.answer_approval", { thread_id: threadId, item_id: itemId, decision })),
      answerQuestion: (itemId, answers) =>
        done(conn.request("thread.answer_question", { thread_id: threadId, item_id: itemId, answers })),
      answerPlan: (itemId, approve, feedback) =>
        done(
          conn.request("thread.answer_plan", {
            thread_id: threadId,
            item_id: itemId,
            approve,
            ...(feedback === undefined ? {} : { feedback }),
          }),
        ),
      setModel: (model, effort) => {
        rememberPick({ model, effort });
        return done(
          conn.request("thread.set_model", { thread_id: threadId, model, ...(effort === undefined ? {} : { effort }) }),
        );
      },
      setMode: (mode) => {
        rememberPick({ mode });
        return done(conn.request("thread.set_mode", { thread_id: threadId, mode }));
      },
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
