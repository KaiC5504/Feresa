import { type Accessor, createEffect, createSignal, on, onCleanup } from "solid-js";

const PREVIEW_EVERY_MS = 300;

type Drawn = { changes(): number; picture(): string | undefined };

/** The small live picture of the `place` Claude uses, while a preview of it is on the screen. Call inside a reactive root. */
export function createPreviews(place: Accessor<string | undefined>, drawnIn: (place: string) => Drawn | undefined) {
  const [previews, setPreviews] = createSignal(0);
  const [picture, setPicture] = createSignal<string>();
  createEffect(
    on([place, () => previews() > 0], ([at, wanted]) => {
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
  return {
    picture,
    /** Pictures come while a preview is on the screen. Call as it is made. */
    watch() {
      setPreviews((count) => count + 1);
      onCleanup(() => setPreviews((count) => count - 1));
    },
  };
}
