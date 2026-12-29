import { type Accessor, createEffect, createMemo, createSignal, on, onCleanup } from "solid-js";
import type { AppState } from "../state/app";
import type { ClaudeWork } from "./works";

const PREVIEW_EVERY_MS = 300;

type Drawn = { changes(): number; picture(): string | undefined };

/** Whether a preview is on the screen. */
export function createWatch() {
  const [previews, setPreviews] = createSignal(0);
  return {
    isWatched: () => previews() > 0,
    /** Pictures come while a preview is on the screen. Call as it is made. */
    watch() {
      setPreviews((count) => count + 1);
      onCleanup(() => setPreviews((count) => count - 1));
    },
  };
}

/** What Claude does in the session in view, found with `workIn`, until its turn is over. */
export const createPreviewed = (state: AppState, workIn: (session: string) => ClaudeWork | undefined) =>
  createMemo(() => {
    const session = state.selectedSession()?.id;
    const work = session === undefined ? undefined : workIn(session);
    return work?.over === false ? work : undefined;
  });

/** The small live picture of the `place` Claude uses, while a preview of it is on the screen. Call inside a reactive root. */
export function createPreviews(place: Accessor<string | undefined>, drawnIn: (place: string) => Drawn | undefined) {
  const { isWatched, watch } = createWatch();
  const [picture, setPicture] = createSignal<string>();
  createEffect(
    on([place, isWatched], ([at, wanted]) => {
      setPicture();
      if (at === undefined || !wanted) return;
      let drawn = 0;
      const every = setInterval(() => {
        const now = drawnIn(at);
        if (document.hidden || now === undefined || now.changes() === drawn) return;
        drawn = now.changes();
        setPicture(now.picture());
      }, PREVIEW_EVERY_MS);
      onCleanup(() => clearInterval(every));
    }),
  );
  return { picture, watch };
}
