import { moveDraft, type Returned, returnDraft, takeDraft, takeReturned } from "./drafts";
import { loadFiles, loadImages } from "./draftImages";

const KEY = "feresa.unsent";

/** By the draft key each message is kept under, the one of the page it goes back to. */
function unsent(): Record<string, string> {
  try {
    return JSON.parse(localStorage.getItem(KEY) ?? "{}") as Record<string, string>;
  } catch {
    return {};
  }
}

function write(all: Record<string, string>) {
  try {
    localStorage.setItem(KEY, JSON.stringify(all));
  } catch {
    // A full or blocked storage only loses the message if Feresa closes before it is sent.
  }
}

/** Keeps a message that takes a while to go, in case Feresa closes first; call the answer once it is settled. */
export function keepUnsent(pageKey: string, message: Returned): () => void {
  const key = `${KEY}.${Date.now().toString(36)}`;
  write({ ...unsent(), [key]: pageKey });
  returnDraft(key, message);
  return () => {
    const { [key]: _, ...rest } = unsent();
    write(rest);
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
