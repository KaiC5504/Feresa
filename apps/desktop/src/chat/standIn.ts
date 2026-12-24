import { type Accessor, createSignal, type Setter } from "solid-js";
import type { Connection } from "../client/connection";
import type { FileAttachment } from "../protocol/FileAttachment";
import type { ImageInput } from "../protocol/ImageInput";
import type { Item } from "../protocol/Item";
import type { Methods } from "../protocol/methods";
import type { Thread } from "../protocol/Thread";
import type { ThreadMeta } from "../protocol/ThreadMeta";
import { typedText } from "./attachments";
import type { Shown } from "./Composer";
import type { Returned } from "./drafts";
import { rememberPick } from "./metaCache";
import type { ThreadStore } from "./threadStore";

const STARTING = "This chat is still being made.";

/** The message the owner sent from the start page. */
export type FirstMessage = { text: string; images: ImageInput[]; mentions: string[]; attachments?: FileAttachment[] };

const TITLE_CHARS = 60;

/**
 * The title the core gives a new chat and its session from their first message (`name_after` in
 * crates/core/src/threads/runtime.rs): its words up to 60 characters, leaving out the `@` references
 * of attachments after the typed text.
 */
export function firstTitle(message: FirstMessage): string | undefined {
  const cut = message.text.lastIndexOf("\n\n");
  const typed = message.attachments?.length && cut >= 0 ? message.text.slice(0, cut) : message.text;
  let title = "";
  for (const word of typed.split(/\s+/)) {
    if (word === "") continue;
    if ([...title].length >= TITLE_CHARS) break;
    title = title === "" ? word : `${title} ${word}`;
  }
  title = [...title].slice(0, TITLE_CHARS).join("");
  return title === "" ? undefined : title;
}

/**
 * The first chat of a session the core is still making, shown from the frame Send is pressed: the
 * message as sent and the turn starting. Anything asked of it waits for `real`, the chat the core
 * made once the message is in it, and goes there. If the core made none, a message sent in it comes
 * back through `onUnsent` rather than failing in a box that is gone.
 */
export function createStandInStore(
  conn: Connection,
  options: {
    thread: Thread;
    message: FirstMessage;
    meta: ThreadMeta;
    workdir: string;
    sentAt: number;
    real: Promise<string>;
    /** Called as a view of the chat goes, once its message box has saved its draft. */
    onGone(): void;
    onUnsent(message: Returned): void;
  },
): ThreadStore & { settled(): Promise<void> } {
  const { thread, message, real } = options;
  // A start that fails takes the owner back to the start page; whatever waited on it fails with it.
  real.catch(() => {});
  const first: Item = {
    id: `${thread.id}-message`,
    at_ms: options.sentAt,
    body: {
      type: "user_message",
      text: message.text,
      images: message.images.map((image, i) => ({ id: String(i), media_type: image.media_type })),
      mentions: message.mentions,
      ...(message.attachments?.length ? { attachments: message.attachments } : {}),
      queued: false,
    },
  };
  const [meta, setMeta] = createSignal(options.meta);
  const [revealed, setRevealed] = createSignal<{ itemId: string }>();
  const locals = new Map<string, [Accessor<unknown>, Setter<unknown>]>();
  const none: Accessor<string[]> = () => [];
  const sending = new Set<Promise<void>>();

  function later<M extends keyof Methods>(method: M, params: (threadId: string) => Methods[M]["params"]) {
    return real.then((threadId) => conn.request(method, params(threadId))).then(() => undefined);
  }

  return {
    phase: () => "ready",
    thread: () => thread,
    status: () => "starting",
    meta,
    running: () => true,
    workdir: () => options.workdir,
    ids: () => [first.id],
    stepsBefore: () => undefined,
    queued: () => [],
    questions: () => [],
    item: (id) => {
      if (id !== first.id) throw new Error("no such item");
      return () => first;
    },
    kindOf: (id) => (id === first.id ? "user_message" : undefined),
    children: () => none,
    local<T>(itemId: string, key: string, initial: T): [Accessor<T>, Setter<T>] {
      const name = `${itemId}\n${key}`;
      let found = locals.get(name);
      if (found === undefined) {
        found = createSignal<unknown>(initial) as [Accessor<unknown>, Setter<unknown>];
        locals.set(name, found);
      }
      return found as unknown as [Accessor<T>, Setter<T>];
    },
    image: (id) => {
      const image = message.images[Number(id)];
      return image === undefined ? Promise.reject(new Error("no such image")) : Promise.resolve(image);
    },
    // Its folder may still be on its way: a worktree is made with the session.
    searchFiles: async () => [],
    hasOlder: () => false,
    loadOlder: async () => 0,
    reopen: async () => {},
    send(text, images, mentions, attachments = [], shown?: Shown) {
      const sent = real.then(
        (threadId) =>
          conn
            .request("thread.send", {
              thread_id: threadId,
              text,
              images,
              mentions,
              ...(attachments.length > 0 ? { attachments } : {}),
            })
            .then(() => undefined),
        () => {
          options.onUnsent({
            text: typedText(text, attachments),
            images: shown?.images ?? images.map((image) => ({ ...image, name: "Image" })),
            files: shown?.files ?? attachments,
          });
        },
      );
      sending.add(sent);
      return sent;
    },
    stop: () => later("thread.stop", (threadId) => ({ thread_id: threadId })),
    sendNow: (itemId) => later("thread.send_now", (threadId) => ({ thread_id: threadId, item_id: itemId })),
    queueHold: (itemId, hold) =>
      later("thread.queue_hold", (threadId) => ({ thread_id: threadId, item_id: itemId, hold })),
    queueRemove: (itemId) => later("thread.queue_remove", (threadId) => ({ thread_id: threadId, item_id: itemId })),
    queueMove: (itemId, before) =>
      later("thread.queue_move", (threadId) => ({
        thread_id: threadId,
        item_id: itemId,
        ...(before === undefined ? {} : { before }),
      })),
    queueEdit: (itemId, changed) =>
      later("thread.queue_edit", (threadId) => ({ thread_id: threadId, item_id: itemId, ...changed })),
    rewindCheck: () => Promise.reject(new Error(STARTING)),
    rewind: () => Promise.reject(new Error(STARTING)),
    rewindUndo: () => Promise.reject(new Error(STARTING)),
    forkCheck: () => Promise.reject(new Error(STARTING)),
    stopTask: (taskId) => later("thread.stop_task", (threadId) => ({ thread_id: threadId, task_id: taskId })),
    // The agent is being started for the message already.
    prewarm() {},
    retry: () => later("thread.retry", (threadId) => ({ thread_id: threadId })),
    answerApproval: (itemId, decision) =>
      later("thread.answer_approval", (threadId) => ({ thread_id: threadId, item_id: itemId, decision })),
    answerQuestion: (itemId, answers) =>
      later("thread.answer_question", (threadId) => ({ thread_id: threadId, item_id: itemId, answers })),
    answerPlan: (itemId, approve, feedback) =>
      later("thread.answer_plan", (threadId) => ({
        thread_id: threadId,
        item_id: itemId,
        approve,
        ...(feedback === undefined ? {} : { feedback }),
      })),
    setModel: (model, effort) => {
      rememberPick({ model, effort });
      setMeta((now) => ({
        ...now,
        model,
        effort: effort ?? now.effort,
        efforts: now.model_efforts?.find((m) => m.model === model)?.efforts ?? now.efforts,
      }));
      return later("thread.set_model", (threadId) => ({
        thread_id: threadId,
        model,
        ...(effort === undefined ? {} : { effort }),
      }));
    },
    setMode: (mode) => {
      rememberPick({ mode });
      setMeta((now) => ({ ...now, mode }));
      return later("thread.set_mode", (threadId) => ({ thread_id: threadId, mode }));
    },
    reveal: (itemId) => setRevealed({ itemId }),
    revealed,
    dispose: () => options.onGone(),
    /** Resolves once every message sent in it has gone on or come back. */
    settled: () => Promise.allSettled(sending).then(() => undefined),
  };
}
