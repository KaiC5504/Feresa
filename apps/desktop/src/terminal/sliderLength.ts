/**
 * Keeps xterm's scrollbar slider at least `min` px long; xterm's own floor is 20 px. The slider
 * keeps its travel, so it still meets both ends of the strip. Returns the stop function.
 */
export function keepSliderLength(slider: HTMLElement, min: number): () => void {
  let top = 0;
  let height = 0;
  let written = { top: "", height: "" };
  const fix = () => {
    const style = slider.style;
    // xterm writes a value only when its own changes, so whatever differs from ours is xterm's.
    if (style.top !== written.top) top = parseFloat(style.top) || 0;
    if (style.height !== written.height) height = parseFloat(style.height) || 0;
    const track = slider.parentElement?.clientHeight ?? 0;
    const length = Math.max(height, Math.min(min, track));
    const travel = track - height;
    style.top = `${travel > 0 ? (top * (track - length)) / travel : top}px`;
    style.height = `${length}px`;
    // Read back, as the browser may round what it was given.
    written = { top: style.top, height: style.height };
    observer.takeRecords();
  };
  const observer = new MutationObserver(fix);
  observer.observe(slider, { attributes: true, attributeFilter: ["style"] });
  fix();
  return () => observer.disconnect();
}
