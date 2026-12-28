import { createSignal } from "solid-js";
import { fullPath, typedText } from "./attachments";
import type { Shown } from "./Composer";
import { type DraftFile, type DraftImage, keepFiles, keepImages, loadFiles, loadImages } from "./draftImages";
import { chatDraftKey, returnDraft, takeDraft } from "./drafts";
import { questionState } from "./questionState";
import type { ItemBody } from "../protocol/ItemBody";
import type { Message } from "./chatCalls";
import type { ThreadStore } from "./threadStore";

/** A queued message open in the message box, with the text and a mark of the attachments it had. */
export type QueueEdit = { itemId: string; text: string; mentions: string[]; attached: string };

const SENT_BEFORE = "That message went out before your change was saved. Here is your changed text.";

const KEPT = "feresa.edits";

function kept(): Record<string, QueueEdit> {
  try {
    return JSON.parse(localStorage.getItem(KEPT) ?? "{}") as Record<string, QueueEdit>;
  } catch {
    return {};
  }
}

// By chat, and kept across windows: the changed text is a draft that only its edit leads back to.
const [edits, showEdits] = createSignal(kept());
/** The chats whose edit this window keeps from going out; one left by an earlier window is not yet. */
const holding = new Set<string>();

function setEdits(next: Record<string, QueueEdit>) {
  showEdits(next);
  try {
    localStorage.setItem(KEPT, JSON.stringify(next));
  } catch {
    // A blocked storage keeps the edit for this window only.
  }
}

/** Every image and file in it, short enough to compare and keep. */
const markOf = (images: Pick<DraftImage, "data_base64">[], files: Pick<DraftFile, "path">[]) =>
  [...images.map(({ data_base64: data }) => `${data.length} ${data.slice(-24)}`), ...files.map((file) => file.path)].join("\n");

export const editIn = (threadId: string): QueueEdit | undefined => edits()[threadId];

/** The changed text has a draft of its own, so the one in the message box waits untouched. */
export const editDraftKey = (threadId: string, itemId: string) => `${chatDraftKey(threadId)}#edit:${itemId}`;

/** An edit in any chat, in view or not, that a new window would let go out as it was. */
export const holdsEdit = () => holding.size > 0;

export function holdEdit(store: ThreadStore, threadId: string, edit: QueueEdit) {
  holding.add(threadId);
  void store.queueHold(edit.itemId, true).catch(() => {});
}

/** A sent message as the message box had it. */
export async function asDraft(store: ThreadStore, body: Extract<ItemBody, { type: "user_message" }>) {
  const loaded = await Promise.all(body.images.map((image) => store.image(image.id)));
  const attachments = body.attachments ?? [];
  return {
    text: typedText(body.text, attachments),
    images: loaded.map((image): DraftImage => ({ ...image, name: "Image" })),
    files: attachments.map((file): DraftFile => ({ ...file, path: fullPath(file.path, store.workdir()) })),
  };
}

export async function startEdit(store: ThreadStore, threadId: string, itemId: string) {
  const body = store.item(itemId)().body;
  if (body.type !== "user_message") return;
  await store.queueHold(itemId, true);
  const { text, images, files } = await asDraft(store, body).catch((error: unknown) => {
    void store.queueHold(itemId, false).catch(() => {});
    throw error;
  });
  const key = editDraftKey(threadId, itemId);
  takeDraft(key);
  keepImages(key, images);
  keepFiles(key, files);
  returnDraft(key, { text, images, files });
  // The message box is behind an open question.
  for (const id of store.questions()) questionState(store, id).folded[1](true);
  holding.add(threadId);
  setEdits({ ...edits(), [threadId]: { itemId, text, mentions: body.mentions, attached: markOf(images, files) } });
}

function close(threadId: string, edit: QueueEdit) {
  if (editIn(threadId) !== edit) return;
  holding.delete(threadId);
  const { [threadId]: _, ...rest } = edits();
  setEdits(rest);
}

/** Its draft goes once the message box of the edit has gone, which saves it as it goes. */
function drop(threadId: string, edit: QueueEdit) {
  close(threadId, edit);
  queueMicrotask(() => takeDraft(editDraftKey(threadId, edit.itemId)));
}

export function cancelEdit(store: ThreadStore, threadId: string, edit: QueueEdit) {
  void store.queueHold(edit.itemId, false).catch(() => {});
  drop(threadId, edit);
}

export async function saveEdit(store: ThreadStore, threadId: string, edit: QueueEdit, message: Message, shown: Shown) {
  try {
    await store.queueEdit(edit.itemId, message);
  } catch (error) {
    // Still open: the message box puts the text back itself, with why.
    if (editIn(threadId) === edit) throw error;
    returnDraft(chatDraftKey(threadId), {
      text: typedText(message.text, message.attachments),
      ...shown,
      problem: SENT_BEFORE,
    });
    return;
  }
  drop(threadId, edit);
}

/** The message is queued no longer, so what was changed in it goes to the message box. */
export async function overtaken(threadId: string, edit: QueueEdit) {
  close(threadId, edit);
  const key = editDraftKey(threadId, edit.itemId);
  // An edit of an earlier window has its attachments still to be read.
  await Promise.all([loadImages(key), loadFiles(key)]);
  const draft = takeDraft(key);
  const attached = markOf(draft.images, draft.files);
  const empty = draft.text === "" && attached === "";
  if (!empty && (draft.text !== edit.text || attached !== edit.attached))
    returnDraft(chatDraftKey(threadId), { ...draft, problem: SENT_BEFORE });
}

/** Reads the edits left open, as a new window does. */
export function readEdits() {
  holding.clear();
  showEdits(kept());
}
