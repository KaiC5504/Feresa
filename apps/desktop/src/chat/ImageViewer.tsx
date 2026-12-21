import { batch, createSignal, onCleanup, onMount, Show } from "solid-js";
import { render } from "solid-js/web";
import { ChatIcon } from "./icons";
import "./ImageViewer.css";

const FLIGHT_MS = 300;
const FADE_MS = 200;
const EASE = "cubic-bezier(0.22, 1, 0.36, 1)";
/** Room around the picture for the close button, the arrows and the count. */
const MARGIN = 64;
/** Keyframes for a picture its thumbnail crops: enough that it never visibly stretches on the way. */
const CROP_STEPS = 16;

type Rect = { x: number; y: number; w: number; h: number };

export type ViewerOptions = {
  /** The pictures' URLs, in order. */
  sources: string[];
  index: number;
  /** A picture's thumbnail: the picture grows from it, and goes back into it while it is on screen. */
  thumb(index: number): HTMLElement | undefined;
};

let showing = false;

/** Shows the pictures large over the whole window, starting at `index`. */
export async function openImageViewer(options: ViewerOptions): Promise<void> {
  if (showing) return;
  showing = true;
  const first = await decoded(options.sources[options.index]!, label(options.index, options.sources.length));
  if (first.width === 0) {
    showing = false;
    return;
  }
  const host = document.body.appendChild(document.createElement("div"));
  const dispose = render(
    () => (
      <Viewer
        {...options}
        first={first}
        onGone={() => {
          dispose();
          host.remove();
          showing = false;
        }}
      />
    ),
    host,
  );
}

/** `decoder` holds the decoded picture in the cache, so the `img` shown later has it at once. */
type Picture = { src: string; alt: string; width: number; height: number; decoder: HTMLImageElement };

const label = (i: number, count: number) => (count > 1 ? `Image ${i + 1} of ${count}` : "Image");

/** Decoded before it is shown, so the first frame of the flight already has the picture in it. */
function decoded(src: string, alt: string): Promise<Picture> {
  const decoder = new Image();
  decoder.src = src;
  // One that cannot be decoded has a width of 0.
  const read = () => ({ src, alt, width: decoder.naturalWidth, height: decoder.naturalHeight, decoder });
  return decoder.decode().then(read, read);
}

/** Centred with room around it, and never more than one device pixel per pixel of the picture. */
function fit(picture: Picture): Rect {
  const dpr = window.devicePixelRatio;
  const vw = window.innerWidth;
  const vh = window.innerHeight;
  const scale = Math.min(
    1 / dpr,
    Math.max(1, vw - 2 * MARGIN) / picture.width,
    Math.max(1, vh - 2 * MARGIN) / picture.height,
  );
  const w = picture.width * scale;
  const h = picture.height * scale;
  // On whole device pixels, so a picture shown at its own size stays sharp.
  const snap = (v: number) => Math.round(v * dpr) / dpr;
  return { x: snap((vw - w) / 2), y: snap((vh - h) / 2), w, h };
}

function boxOf(el: HTMLElement): Rect | undefined {
  if (!el.isConnected) return undefined;
  const r = el.getBoundingClientRect();
  return r.width > 0 && r.height > 0 ? { x: r.left, y: r.top, w: r.width, h: r.height } : undefined;
}

/** The thumbnail's box while nothing covers it: not scrolled out of the chat, not under the composer. */
function landing(el: HTMLElement | undefined): Rect | undefined {
  if (el === undefined) return undefined;
  const box = boxOf(el);
  if (box === undefined) return undefined;
  const x = box.x + box.w / 2;
  const seen = [box.y + 2, box.y + box.h / 2, box.y + box.h - 2].every((y) => {
    const hit = document.elementFromPoint(x, y);
    return hit !== null && el.contains(hit);
  });
  return seen ? box : undefined;
}

/** The transform that puts a frame laid out at `home` over `at`. */
const placed = (home: Rect, at: Rect) =>
  `translate(${at.x - home.x}px, ${at.y - home.y}px) scale(${at.w / home.w}, ${at.h / home.h})`;

/** For the picture in a frame squeezed from `home` to `at`: covers the frame without stretching, as the thumbnail crops it. */
function cover(home: Rect, at: Rect) {
  const sx = at.w / home.w;
  const sy = at.h / home.h;
  const s = Math.max(sx, sy);
  return `scale(${s / sx}, ${s / sy})`;
}

const between = (a: Rect, b: Rect, t: number): Rect => ({
  x: a.x + (b.x - a.x) * t,
  y: a.y + (b.y - a.y) * t,
  w: a.w + (b.w - a.w) * t,
  h: a.h + (b.h - a.h) * t,
});

const sameShape = (a: Rect, b: Rect) => Math.abs(a.w / a.h - b.w / b.h) < 0.01 * (b.w / b.h);

/** Transform only, so the compositor runs it and no frame waits on layout or paint. */
function fly(frame: HTMLElement, img: HTMLElement, home: Rect, from: Rect, to: Rect, fill: FillMode): Animation[] {
  const timing: KeyframeAnimationOptions = { duration: FLIGHT_MS, easing: EASE, fill };
  const moves = [frame.animate([{ transform: placed(home, from) }, { transform: placed(home, to) }], timing)];
  if (!sameShape(from, home) || !sameShape(to, home)) {
    // Same easing, and offsets spaced by progress rather than time, so the two stay in step.
    const steps = Array.from({ length: CROP_STEPS + 1 }, (_, i) => ({
      offset: i / CROP_STEPS,
      transform: cover(home, between(from, to, i / CROP_STEPS)),
    }));
    moves.push(img.animate(steps, timing));
  }
  return moves;
}

const shrunk = (r: Rect): Rect => ({ x: r.x + r.w * 0.02, y: r.y + r.h * 0.02, w: r.w * 0.96, h: r.h * 0.96 });

const box = (r: Rect) => ({ left: `${r.x}px`, top: `${r.y}px`, width: `${r.w}px`, height: `${r.h}px` });

function Viewer(props: ViewerOptions & { first: Picture; onGone(): void }) {
  const opener = document.activeElement instanceof HTMLElement ? document.activeElement : undefined;
  const count = props.sources.length;
  const pictures = new Map([[props.index, Promise.resolve(props.first)]]);
  function picture(i: number) {
    let found = pictures.get(i);
    if (found === undefined) {
      found = decoded(props.sources[i]!, label(i, count));
      pictures.set(i, found);
    }
    return found;
  }

  const [shown, setShown] = createSignal({ index: props.index, ...props.first });
  const [leaving, setLeaving] = createSignal<{ src: string; rect: Rect }>();
  const [phase, setPhase] = createSignal<"opening" | "open" | "closing">("opening");
  const [resized, setResized] = createSignal(0);
  const rect = () => {
    resized();
    return fit(shown());
  };
  const still = () => matchMedia("(prefers-reduced-motion: reduce)").matches;

  let root!: HTMLDivElement;
  let scrim!: HTMLDivElement;
  let frame!: HTMLDivElement;
  let img!: HTMLImageElement;
  let leavingFrame: HTMLDivElement | undefined;
  let controls!: HTMLDivElement;
  let closer!: HTMLButtonElement;
  let prev: HTMLButtonElement | undefined;
  let next: HTMLButtonElement | undefined;
  let opening: Animation[] = [];
  let source: HTMLElement | undefined;
  let target = props.index;

  const onResize = () => setResized((n) => n + 1);
  window.addEventListener("resize", onResize);
  onCleanup(() => window.removeEventListener("resize", onResize));

  /** The picture on show leaves its thumbnail's place empty, as if it had come out of it. */
  function hideThumb(i: number | undefined) {
    source?.removeAttribute("data-viewer-source");
    source = i === undefined ? undefined : props.thumb(i);
    source?.setAttribute("data-viewer-source", "");
  }

  onMount(() => {
    closer.focus({ preventScroll: true });
    const home = rect();
    const thumb = props.thumb(props.index);
    const from = thumb && boxOf(thumb);
    hideThumb(props.index);
    const fade = { duration: FADE_MS, easing: "ease-out" };
    opening =
      still() || from === undefined
        ? [frame, scrim, controls].map((el) => el.animate([{ opacity: 0 }, { opacity: 1 }], fade))
        : [
            ...fly(frame, img, home, from, home, "none"),
            scrim.animate([{ opacity: 0 }, { opacity: 1 }], { duration: FLIGHT_MS, easing: EASE }),
            // As in Bencho's image view: the controls arrive once the picture has nearly landed.
            controls.animate([{ opacity: 0 }, { opacity: 1 }], {
              duration: 160,
              delay: 200,
              easing: "ease-out",
              fill: "backwards",
            }),
          ];
    void Promise.all(opening.map((a) => a.finished)).then(() => {
      if (phase() !== "opening") return;
      setPhase("open");
      props.sources.forEach((_, i) => void picture(i));
    });
  });

  function close() {
    if (phase() === "closing") return;
    const wasOpening = phase() === "opening";
    // Also lets the pointer through, which is how `landing` sees what covers the thumbnail.
    setPhase("closing");
    if (wasOpening) {
      opening.forEach((a) => a.reverse());
      void Promise.all(opening.map((a) => a.finished)).then(finish);
      return;
    }
    const home = rect();
    const to = still() ? undefined : landing(props.thumb(shown().index));
    const gone = { fill: "forwards" as const };
    const moves =
      to === undefined
        ? [
            frame.animate(
              still()
                ? [{ opacity: 1 }, { opacity: 0 }]
                : [
                    { opacity: 1, transform: "none" },
                    { opacity: 0, transform: placed(home, shrunk(home)) },
                  ],
              { duration: FADE_MS, easing: EASE, ...gone },
            ),
            scrim.animate([{ opacity: 1 }, { opacity: 0 }], { duration: FADE_MS, easing: "ease-out", ...gone }),
          ]
        : [
            ...fly(frame, img, home, home, to, "forwards"),
            scrim.animate([{ opacity: 1 }, { opacity: 0 }], { duration: FLIGHT_MS, easing: EASE, ...gone }),
          ];
    moves.push(controls.animate([{ opacity: 1 }, { opacity: 0 }], { duration: 100, easing: "ease-out", ...gone }));
    void Promise.all(moves.map((a) => a.finished)).then(finish);
  }

  function finish() {
    const thumb = props.thumb(shown().index);
    const back = thumb?.isConnected ? thumb : opener;
    hideThumb(undefined);
    props.onGone();
    if (back?.isConnected) back.focus({ preventScroll: true });
  }

  /** A step is a crossfade in place, as a pick is in Bencho's image view; only opening and closing fly. */
  async function step(delta: number): Promise<void> {
    const to = target + delta;
    if (phase() !== "open" || to < 0 || to >= count) return;
    target = to;
    const found = await picture(to);
    if (target !== to || phase() !== "open") return;
    // One that cannot be decoded is passed over, as opening never shows one either.
    if (found.width === 0) {
      if (to + delta >= 0 && to + delta < count) return step(delta);
      target = shown().index;
      return;
    }
    // The arrow that is about to hide at the end hands focus to the other one.
    if (to === 0 && document.activeElement === prev) next?.focus();
    if (to === count - 1 && document.activeElement === next) prev?.focus();
    const old = { src: shown().src, rect: rect() };
    batch(() => {
      setLeaving(old);
      setShown({ index: to, ...found });
    });
    hideThumb(to);
    frame.animate([{ opacity: 0 }, { opacity: 1 }], { duration: FADE_MS, easing: EASE });
    void leavingFrame
      ?.animate([{ opacity: 1 }, { opacity: 0 }], { duration: 120, easing: "ease-out", fill: "forwards" })
      .finished.then(() => {
        if (leaving() === old) setLeaving(undefined);
      });
  }

  function onKeyDown(event: KeyboardEvent) {
    // A modal: the window's own shortcuts wait until it closes.
    event.stopPropagation();
    if (event.key === "Escape") close();
    else if (event.key === "ArrowLeft") void step(-1);
    else if (event.key === "ArrowRight") void step(1);
    else if (event.key === "Tab") {
      const all = [...root.querySelectorAll<HTMLButtonElement>("button:not([hidden])")];
      const at = all.findIndex((button) => button === document.activeElement);
      const back = event.shiftKey;
      all[at === -1 ? (back ? all.length - 1 : 0) : (at + (back ? all.length - 1 : 1)) % all.length]?.focus();
    } else return;
    event.preventDefault();
  }

  return (
    <div
      ref={root}
      class="viewer"
      role="dialog"
      aria-modal="true"
      aria-label="Image viewer"
      tabIndex={-1}
      data-phase={phase()}
      onKeyDown={onKeyDown}
      onClick={close}
    >
      <div ref={scrim} class="viewer-scrim" />
      <Show when={leaving()} keyed>
        {(old) => (
          <div ref={leavingFrame} class="viewer-picture" style={box(old.rect)} aria-hidden="true">
            <img src={old.src} alt="" draggable={false} />
          </div>
        )}
      </Show>
      <Show when={shown()} keyed>
        {(now) => (
          <div ref={frame} class="viewer-picture" style={box(rect())}>
            <img ref={img} src={now.src} alt={now.alt} draggable={false} />
          </div>
        )}
      </Show>
      <div ref={controls} class="viewer-controls">
        <button ref={closer} type="button" class="viewer-close" aria-label="Close" onClick={close}>
          <ChatIcon name="close" />
        </button>
        <Show when={count > 1}>
          <button
            ref={prev}
            type="button"
            class="viewer-arrow viewer-prev"
            aria-label="Previous image"
            hidden={shown().index === 0}
            onClick={(event) => {
              event.stopPropagation();
              void step(-1);
            }}
          >
            <ChatIcon name="chevron" />
          </button>
          <button
            ref={next}
            type="button"
            class="viewer-arrow viewer-next"
            aria-label="Next image"
            hidden={shown().index === count - 1}
            onClick={(event) => {
              event.stopPropagation();
              void step(1);
            }}
          >
            <ChatIcon name="chevron" />
          </button>
          <p class="viewer-count" aria-hidden="true">
            {shown().index + 1} / {count}
          </p>
        </Show>
      </div>
    </div>
  );
}
