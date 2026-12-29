type Point = { x: number; y: number };

/** Where a menu opens under its button. */
export const under = (button: HTMLElement): Point => below(button, 0, 4);

/** Where a context menu opens. The context-menu key gives no pointer position, so it then opens below the element. */
export const menuPoint = (event: MouseEvent & { currentTarget: HTMLElement }, right: number, down: number): Point =>
  event.clientX === 0 && event.clientY === 0
    ? below(event.currentTarget, right, down)
    : { x: event.clientX, y: event.clientY };

export function below(element: HTMLElement, right: number, down: number): Point {
  const box = element.getBoundingClientRect();
  return { x: box.left + right, y: box.bottom + down };
}
