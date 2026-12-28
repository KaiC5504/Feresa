import { without } from "../state/collections";
import { moveDraft, type Returned, returnDraft, takeDraft, takeReturned } from "./drafts";
import { loadFiles, loadImages } from "./draftImages";
import { readStored, writeStored } from "../state/stored";

const KEY = "feresa.unsent";

/** By the draft key each message is kept under, the one of the page it goes back to. */
const unsent = () => readStored<Record<string, string>>(KEY, {});
const write = (all: Record<string, string>) => writeStored(KEY, JSON.stringify(all));

/** Keeps a message that takes a while to go, in case Feresa closes first; call the answer once it is settled. */
export function keepUnsent(pageKey: string, message: Returned): () => void {
  const key = `${KEY}.${Date.now().toString(36)}`;
  write({ ...unsent(), [key]: pageKey });
  returnDraft(key, message);
  return () => {
    write(without(unsent(), key));
    takeDraft(key);
    takeReturned(key);
  };
}

/** Puts the messages an earlier window kept back on their start pages. */
export async function giveBackUnsent() {
  const left = Object.entries(unsent());
  write({});
  for (const [key, pageKey] of left) {
    await Promise.all([loadImages(key), loadFiles(key)]);
    moveDraft(key, pageKey);
  }
}
