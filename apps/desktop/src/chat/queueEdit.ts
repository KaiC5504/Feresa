import { createSignal } from "solid-js";
import { fullPath, typedText } from "./attachments";
import type { Shown } from "./Composer";
import { keepFiles, keepImages } from "./draftImages";
import { chatDraftKey, returnDraft, takeDraft } from "./drafts";
import type { Message, ThreadStore } from "./threadStore";

/** A queued message open in the message box, with the text it had. */
export type QueueEdit = { itemId: string; text: string; mentions: string[] };

const SENT_BEFORE = "That message went out before your change was saved. Here is your changed text.";

// Kept for the window, so an edit is still open after a look at another chat.
const [edits, setEdits] = createSignal<Record<string, QueueEdit>>({});

export const editIn = (threadId: string): QueueEdit | undefined => edits()[threadId];

/** The changed text has a draft of its own, so the one in the message box waits untouched. */
export const editDraftKey = (threadId: string, itemId: string) => `${chatDraftKey(threadId)}#edit:${itemId}`;

export async function startEdit(store: ThreadStore, threadId: string, itemId: string) {
  const body = store.item(itemId)().body;
  if (body.type !== "user_message") return;
  await store.queueHold(itemId, true);
  const loaded = await Promise.all(body.images.map((image) => store.image(image.id))).catch((error: unknown) => {
    void store.queueHold(itemId, false).catch(() => {});
    throw error;
  });
  const attachments = body.attachments ?? [];
  const text = typedText(body.text, attachments);
  const images = loaded.map((image) => ({ ...image, name: "Image" }));
  const files = attachments.map((file) => ({ ...file, path: fullPath(file.path, store.workdir()) }));
  const key = editDraftKey(threadId, itemId);
  takeDraft(key);
  keepImages(key, images);
  keepFiles(key, files);
  returnDraft(key, { text, images, files });
  setEdits((all) => ({ ...all, [threadId]: { itemId, text, mentions: body.mentions } }));
}

function close(threadId: string, edit: QueueEdit) {
  if (editIn(threadId) !== edit) return;
  setEdits(({ [threadId]: _, ...rest }) => rest);
}

/** Once the message box of the edit has gone, which saves its draft as it goes. */
function afterClose(threadId: string, edit: QueueEdit, use: (draft: ReturnType<typeof takeDraft>) => void) {
  close(threadId, edit);
  queueMicrotask(() => use(takeDraft(editDraftKey(threadId, edit.itemId))));
}

export function cancelEdit(store: ThreadStore, threadId: string, edit: QueueEdit) {
  void store.queueHold(edit.itemId, false).catch(() => {});
  afterClose(threadId, edit, () => {});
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
  afterClose(threadId, edit, () => {});
}

/** The message is queued no longer, so what was changed in it goes to the message box. */
export function overtaken(threadId: string, edit: QueueEdit) {
  afterClose(threadId, edit, (draft) => {
    const changed = draft.text !== "" && draft.text !== edit.text;
    if (changed) returnDraft(chatDraftKey(threadId), { ...draft, problem: SENT_BEFORE });
  });
}

/** Closes every edit, as in a new window. */
export function forgetEdits() {
  setEdits({});
}
