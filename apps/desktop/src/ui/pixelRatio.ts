import { createSignal, onCleanup } from "solid-js";

/** Device pixels per CSS pixel, kept current when the display scale changes or the window moves screens. */
export function createPixelRatio() {
  const [ratio, setRatio] = createSignal(window.devicePixelRatio || 1);
  let query: MediaQueryList | undefined;
  const watch = () => {
    query?.removeEventListener("change", watch);
    setRatio(window.devicePixelRatio || 1);
    query = window.matchMedia?.(`(resolution: ${window.devicePixelRatio || 1}dppx)`);
    query?.addEventListener("change", watch);
  };
  watch();
  onCleanup(() => query?.removeEventListener("change", watch));
  return ratio;
}
