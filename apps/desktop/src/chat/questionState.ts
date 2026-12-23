import type { Accessor, Setter } from "solid-js";
import type { QuestionPrompt } from "../protocol/QuestionPrompt";
import type { ThreadStore } from "./threadStore";

/** What the owner has done with a question so far; it outlives the card, as after a look at another chat. */
export type QuestionState = {
  step: [Accessor<number>, Setter<number>];
  /** The labels picked, and the text typed, for each prompt. */
  picked: [Accessor<string[][]>, Setter<string[][]>];
  typed: [Accessor<string[]>, Setter<string[]>];
  folded: [Accessor<boolean>, Setter<boolean>];
  sent: [Accessor<boolean>, Setter<boolean>];
  failed: [Accessor<boolean>, Setter<boolean>];
};

export function questionState(store: ThreadStore, id: string): QuestionState {
  return {
    step: store.local(id, "step", 0),
    picked: store.local<string[][]>(id, "picked", []),
    typed: store.local<string[]>(id, "typed", []),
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
