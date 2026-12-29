import { createEffect, onCleanup, onMount } from "solid-js";

/**
 * Has `measure` run at once and whenever something it reads changes, with each new size of the area, and on every frame
 * while a side panel eases open or shut and the area moves along.
 */
export function keepMeasured(area: () => HTMLElement, isMoving: () => boolean, measure: () => void) {
  createEffect(() => {
    measure();
    if (!isMoving()) return;
    let frame = requestAnimationFrame(function follow() {
      measure();
      frame = requestAnimationFrame(follow);
    });
    onCleanup(() => cancelAnimationFrame(frame));
  });
  onMount(() => {
    const observer = new ResizeObserver(measure);
    observer.observe(area());
    onCleanup(() => observer.disconnect());
  });
}
