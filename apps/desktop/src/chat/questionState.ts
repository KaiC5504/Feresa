import type { Accessor, Setter } from "solid-js";
import type { QuestionPrompt } from "../protocol/QuestionPrompt";
import type { ThreadStore } from "./threadStore";

/** What the owner has done with a question so far. The place and the answers are kept until they are sent. */
export type QuestionState = {
  step: [Accessor<number>, Setter<number>];
  /** The labels picked, and the text typed, for each prompt. */
  picked: [Accessor<string[][]>, Setter<string[][]>];
  typed: [Accessor<string[]>, Setter<string[]>];
  folded: [Accessor<boolean>, Setter<boolean>];
  sent: [Accessor<boolean>, Setter<boolean>];
  failed: [Accessor<boolean>, Setter<boolean>];
};

type Kept = { step: number; picked: string[][]; typed: string[] };

const keyOf = (id: string) => `feresa.answers.${id}`;

function kept(id: string): Partial<Kept> {
  try {
    return JSON.parse(localStorage.getItem(keyOf(id)) ?? "{}") as Partial<Kept>;
  } catch {
    return {};
  }
}

export function keepAnswers(id: string, now: Kept) {
  const begun = now.picked.some((picks) => picks?.length > 0) || now.typed.some((text) => text);
  try {
    if (begun) localStorage.setItem(keyOf(id), JSON.stringify(now));
    else localStorage.removeItem(keyOf(id));
  } catch {
    // A blocked storage keeps them for as long as the chat is in view.
  }
}

export const dropAnswers = (id: string) => localStorage.removeItem(keyOf(id));

export function questionState(store: ThreadStore, id: string): QuestionState {
  const { step = 0, picked = [], typed = [] } = kept(id);
  return {
    step: store.local(id, "step", step),
    picked: store.local(id, "picked", picked),
    typed: store.local(id, "typed", typed),
    folded: store.local(id, "folded", false),
    sent: store.local(id, "sent", false),
    failed: store.local(id, "failed", false),
  };
}

/** One list of answers for each prompt: what was picked, in the order of the options, then what was typed. */
export function answersOf(state: QuestionState, prompts: QuestionPrompt[]): string[][] {
  return prompts.map((prompt, i) => {
    const picks = prompt.options.map((option) => option.label).filter((label) => state.picked[0]()[i]?.includes(label));
    const own = state.typed[0]()[i]?.trim() ?? "";
    return own === "" ? picks : [...picks, own];
  });
}

const RECOMMENDED = /\s*\(recommended\)\s*$/i;

/** Claude marks the option it would take in its label; the card shows that as a tag instead. */
export function labelOf(label: string): { text: string; recommended: boolean } {
  return { text: label.replace(RECOMMENDED, ""), recommended: RECOMMENDED.test(label) };
}
