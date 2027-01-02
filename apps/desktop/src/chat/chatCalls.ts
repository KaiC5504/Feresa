import { type Accessor, createSignal, type Setter } from "solid-js";
import type { Connection } from "../client/connection";
import type { Decision } from "../protocol/Decision";
import type { FileAttachment } from "../protocol/FileAttachment";
import type { ImageInput } from "../protocol/ImageInput";
import type { Methods } from "../protocol/methods";
import { getOrMake } from "../state/collections";
import { rememberPick } from "./metaCache";

/** `attachments` are already in `text`, as for a message sent. */
export type Message = { text: string; images: ImageInput[]; mentions: string[]; attachments: FileAttachment[] };

type Ask = <M extends keyof Methods>(method: M, params: Omit<Methods[M]["params"], "thread_id">) => Promise<void>;

/** Asks `method` of one chat, and answers once it is done. */
export const askOf =
  (conn: Connection, threadId: string): Ask =>
  (method, params) =>
    conn.request(method, { thread_id: threadId, ...params } as Methods[typeof method]["params"]).then(() => undefined);

/** What can be asked of a chat. */
export function chatCalls(ask: Ask) {
  return {
    /** `attachments` are already in `text` as `@` references; the message shows them as chips. */
    send: (text: string, images: ImageInput[], mentions: string[], attachments: FileAttachment[] = []) =>
      ask("thread.send", { text, images, mentions, attachments: attachments.length > 0 ? attachments : undefined }),
    stop: () => ask("thread.stop", {}),
    /** Gets a queued message to the agent at once, ahead of the others; nothing the agent is at is stopped. */
    sendNow: (itemId: string) => ask("thread.send_now", { item_id: itemId }),
    /** While held, a queued message is open in the message box and does not go out. */
    queueHold: (itemId: string, hold: boolean) => ask("thread.queue_hold", { item_id: itemId, hold }),
    queueRemove: (itemId: string) => ask("thread.queue_remove", { item_id: itemId }),
    /** Puts a queued message in front of another one, or last. */
    queueMove: (itemId: string, before?: string) => ask("thread.queue_move", { item_id: itemId, before }),
    /** Changes a queued message and lets go of it. */
    queueEdit: (itemId: string, message: Message) => ask("thread.queue_edit", { item_id: itemId, ...message }),
    /** Stops one task of the meta's `background_tasks`; the turn and the other tasks carry on. */
    stopTask: (taskId: string) => ask("thread.stop_task", { task_id: taskId }),
    /** For a failed thread: carries on the turn it gave up on, or starts its agent again and sends the message it never got. */
    retry: () => ask("thread.retry", {}),
    answerApproval: (itemId: string, decision: Decision) => ask("thread.answer_approval", { item_id: itemId, decision }),
    /** Has the separate Claude read a held command once more, after it could not. */
    checkHeld: (itemId: string) => ask("thread.check_held", { item_id: itemId }),
    answerQuestion: (itemId: string, answers: string[][]) => ask("thread.answer_question", { item_id: itemId, answers }),
    answerPlan: (itemId: string, approve: boolean, feedback?: string) => ask("thread.answer_plan", { item_id: itemId, approve, feedback }),
    setModel(model: string, effort?: string) {
      rememberPick({ model, effort });
      return ask("thread.set_model", { model, effort });
    },
    setMode(mode: string) {
      rememberPick({ mode });
      return ask("thread.set_mode", { mode });
    },
  };
}

/** View state of an item, such as an open fold or a typed answer, that outlives its row leaving the window. */
export function createLocals() {
  const locals = new Map<string, [Accessor<unknown>, Setter<unknown>]>();
  return <T>(itemId: string, key: string, initial: T): [Accessor<T>, Setter<T>] => {
    const made = getOrMake(locals, `${itemId}\n${key}`, () => createSignal<unknown>(initial));
    return made as unknown as [Accessor<T>, Setter<T>];
  };
}
