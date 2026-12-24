import { createSignal } from "solid-js";
import { type DraftFile, type DraftImage, heldFiles, heldImages, keepFiles, keepImages } from "./draftImages";

export const chatDraftKey = (threadId: string) => `feresa.draft.${threadId}`;

/** A message that did not go, or a draft moved to another chat, handed to the composer that keeps the draft. */
export type Returned = {
  text: string;
  images: DraftImage[];
  files: DraftFile[];
  problem?: string;
  /** It takes the draft's place, but only while that is still this text. */
  over?: string;
};

const [returned, setReturned] = createSignal<Record<string, Returned>>({});

/** One draft holding both: the texts a blank line apart, every picture, and each file once. */
export function joinDrafts(first: Returned, then: Returned): Returned {
  const problem = then.problem ?? first.problem;
  return {
    text: [first.text, then.text].filter((text) => text !== "").join("\n\n"),
    images: [...first.images, ...then.images],
    files: [...first.files, ...then.files.filter((file) => !first.files.some((f) => f.path === file.path))],
    ...(problem === undefined ? {} : { problem }),
  };
}

/** Puts a message back as the draft under `draftKey`, with why it failed if it did; a composer open on it shows it at once. */
export function returnDraft(draftKey: string, back: Returned) {
  try {
    if (localStorage.getItem(draftKey) === null) localStorage.setItem(draftKey, back.text);
  } catch {
    // The composer open on the draft still gets the text; only a later visit loses it.
  }
  if (back.images.length > 0 && !heldImages(draftKey)?.length) keepImages(draftKey, back.images);
  if (back.files.length > 0 && !heldFiles(draftKey)?.length) keepFiles(draftKey, back.files);
  setReturned((all) => ({ ...all, [draftKey]: back }));
}

export const returnedTo = (draftKey: string): Returned | undefined => returned()[draftKey];

export function takeReturned(draftKey: string) {
  setReturned(({ [draftKey]: _, ...rest }) => rest);
}

/** Takes the draft kept under `from`, its text, pictures and files, out of the store. */
export function takeDraft(from: string): Returned {
  let text = "";
  try {
    text = localStorage.getItem(from) ?? "";
    localStorage.removeItem(from);
  } catch {
    // A blocked storage kept no text to move.
  }
  const images = heldImages(from) ?? [];
  const files = heldFiles(from) ?? [];
  if (images.length > 0) keepImages(from, []);
  if (files.length > 0) keepFiles(from, []);
  return { text, images, files };
}

/** Moves the draft kept under `from` to the composer under `to`. */
export function moveDraft(from: string, to: string) {
  const draft = takeDraft(from);
  if (draft.text !== "" || draft.images.length > 0 || draft.files.length > 0) returnDraft(to, draft);
}
