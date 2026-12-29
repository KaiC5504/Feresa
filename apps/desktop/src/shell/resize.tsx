import { createSignal } from "solid-js";
import { readStored, writeStored } from "../state/stored";
import "./resize.css";

const KEY_STEP = 16;

/**
 * A width the owner drags from one edge, kept in localStorage: the sidebar's right edge, the
 * right panel's left edge. From a top edge it is a height. Double-click puts it back; the arrow keys move the edge in steps.
 */
export function createResizable(options: {
  key: string;
  min: number;
  max: number;
  initial: number;
  /** The side the edge sits on, so dragging or pressing toward the outside makes it wider. */
  edge: "right" | "left" | "top";
}) {
  const clamp = (width: number) => Math.min(options.max, Math.max(options.min, Math.round(width)));
  const outward = options.edge === "right" ? 1 : -1;
  const upright = options.edge !== "top";
  const along = (event: PointerEvent) => (upright ? event.clientX : event.clientY);

  const stored = Number(readStored<unknown>(options.key, 0));
  const [width, setWidth] = createSignal(stored > 0 ? clamp(stored) : options.initial);
  const [drag, setDrag] = createSignal<{ from: number; fromWidth: number }>();
  const remember = () => writeStored(options.key, String(width()));

  function onKeyDown(event: KeyboardEvent) {
    const [back, on] = upright ? ["ArrowLeft", "ArrowRight"] : ["ArrowUp", "ArrowDown"];
    const step = event.key === on ? KEY_STEP : event.key === back ? -KEY_STEP : 0;
    if (step === 0) return;
    event.preventDefault();
    setWidth((now) => clamp(now + step * outward));
    remember();
  }

  function Handle(props: { label: string; class: string }) {
    return (
      <div
        class={`resize-handle ${props.class}`}
        role="separator"
        tabindex="0"
        aria-label={props.label}
        aria-orientation={upright ? "vertical" : "horizontal"}
        aria-valuemin={options.min}
        aria-valuemax={options.max}
        aria-valuenow={width()}
        data-dragging={drag() === undefined ? undefined : ""}
        onPointerDown={(event) => {
          if (event.button !== 0) return;
          // Keeps the drag from selecting text beside the edge.
          event.preventDefault();
          event.currentTarget.setPointerCapture(event.pointerId);
          setDrag({ from: along(event), fromWidth: width() });
        }}
        onPointerMove={(event) => {
          const start = drag();
          if (start !== undefined) setWidth(clamp(start.fromWidth + (along(event) - start.from) * outward));
        }}
        onLostPointerCapture={() => {
          if (drag() === undefined) return;
          setDrag(undefined);
          remember();
        }}
        onDblClick={() => {
          setWidth(options.initial);
          remember();
        }}
        onKeyDown={onKeyDown}
      />
    );
  }

  return { width, Handle };
}

export type Resizable = ReturnType<typeof createResizable>;
