import { cleanup, fireEvent, screen, within } from "@solidjs/testing-library";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { openImageViewer } from "./ImageViewer";
import { makeItem, renderChat, settle, stubLayout } from "./testing";

type Played = {
  el: Element;
  keyframes: Keyframe[];
  options: KeyframeAnimationOptions;
  reversed: boolean;
  finish(): void;
};

let played: Played[] = [];
let reduce = false;
let thumbSize = { w: 170, h: 96 };
/** What `document.elementFromPoint` finds: the thumbnail, unless the test has scrolled it away. */
let covered = false;

beforeAll(() => {
  stubLayout();
  Element.prototype.animate = function (this: Element, keyframes, options) {
    let finish!: () => void;
    const finished = new Promise<void>((resolve) => (finish = resolve));
    const entry: Played = {
      el: this,
      keyframes: keyframes as Keyframe[],
      options: options as KeyframeAnimationOptions,
      reversed: false,
      finish,
    };
    played.push(entry);
    return { finished, reverse: () => (entry.reversed = true) } as unknown as Animation;
  };
  HTMLImageElement.prototype.decode = () => Promise.resolve();
  Object.defineProperty(HTMLImageElement.prototype, "naturalWidth", { configurable: true, get: () => 1600 });
  Object.defineProperty(HTMLImageElement.prototype, "naturalHeight", { configurable: true, get: () => 900 });
  window.matchMedia = ((query: string) => ({ matches: reduce, media: query })) as typeof window.matchMedia;
  const realRect = HTMLElement.prototype.getBoundingClientRect;
  HTMLElement.prototype.getBoundingClientRect = function (this: HTMLElement) {
    if (!this.classList.contains("user-image")) return realRect.call(this);
    const i = [...this.parentElement!.children].indexOf(this);
    return new DOMRect(100 + i * 200, 500, thumbSize.w, thumbSize.h);
  };
  document.elementFromPoint = (x: number, y: number) => {
    if (covered) return document.body;
    return [...document.querySelectorAll<HTMLElement>(".user-image")].find((el) => {
      const r = el.getBoundingClientRect();
      return x >= r.left && x <= r.right && y >= r.top && y <= r.bottom;
    }) ?? document.body;
  };
});

beforeEach(() => {
  played = [];
  reduce = false;
  covered = false;
  thumbSize = { w: 170, h: 96 };
});

async function finishAll() {
  for (const animation of played) animation.finish();
  await settle();
}

afterEach(async () => {
  const dialog = screen.queryByRole("dialog");
  if (dialog !== null) {
    fireEvent.keyDown(dialog, { key: "Escape" });
    await finishAll();
  }
  cleanup();
  localStorage.clear();
});

function message(images: number) {
  return makeItem("u", {
    type: "user_message",
    text: "Look at these",
    images: Array.from({ length: images }, () => ({
      id: "img-issues",
      media_type: "image/svg+xml",
      width: 1600,
      height: 900,
    })),
    mentions: [],
    queued: false,
  });
}

async function openChat(images: number, at = 0) {
  const view = renderChat({ items: [message(images)] });
  await settle();
  await settle();
  const thumbs = view.getAllByRole("button", { name: "View image" });
  fireEvent.click(thumbs[at]!);
  await settle();
  const dialog = screen.getByRole("dialog", { name: "Image viewer" });
  return { view, thumbs, dialog, controls: within(dialog) };
}

const pictureMoves = () => played.filter((p) => p.el.classList.contains("viewer-picture"));
const press = (key: string, extra: Partial<KeyboardEventInit> = {}) =>
  fireEvent.keyDown(document.activeElement!, { key, ...extra });

describe("image viewer", () => {
  it("grows a sent image from its thumbnail, and Esc puts it back with focus on the thumbnail", async () => {
    const { thumbs, controls } = await openChat(1);
    const thumb = thumbs[0]!;
    expect(document.activeElement).toBe(controls.getByRole("button", { name: "Close" }));
    expect(thumb.hasAttribute("data-viewer-source")).toBe(true);
    expect(controls.getByRole("img", { name: "Image" })).toBeTruthy();

    // 1600 by 900 fitted to 1024 by 768 with 64 px around it: 896 by 504 at (64, 132).
    const [open] = pictureMoves();
    expect(open!.options).toMatchObject({ duration: 300, easing: "cubic-bezier(0.22, 1, 0.36, 1)" });
    expect(open!.keyframes[0]!.transform).toMatch(/^translate\(36px, 368px\) scale\(0\.1897\d*, 0\.1904\d*\)$/);
    expect(open!.keyframes[1]!.transform).toBe("translate(0px, 0px) scale(1, 1)");
    expect(document.querySelector<HTMLElement>(".viewer-picture")!.style.left).toBe("64px");
    for (const animation of played) {
      for (const frame of animation.keyframes) {
        expect(Object.keys(frame).filter((k) => k !== "offset")).toSatisfy((keys: string[]) =>
          keys.every((k) => k === "transform" || k === "opacity"),
        );
      }
    }
    expect(played.some((p) => p.el.classList.contains("viewer-scrim"))).toBe(true);

    await finishAll();
    played = [];
    press("Escape");
    const [back] = pictureMoves();
    expect(back!.keyframes[0]!.transform).toBe("translate(0px, 0px) scale(1, 1)");
    expect(back!.keyframes[1]!.transform).toBe(open!.keyframes[0]!.transform);
    expect(back!.options.fill).toBe("forwards");
    expect(screen.getByRole("dialog")).toBeTruthy();

    await finishAll();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(thumb.hasAttribute("data-viewer-source")).toBe(false);
    expect(document.activeElement).toBe(thumb);
  });

  it("steps through several images with the arrow keys and buttons, stopping at either end", async () => {
    const { thumbs, controls } = await openChat(3, 1);
    const count = () => document.querySelector(".viewer-count")!.textContent;
    expect(count()).toBe("2 / 3");
    // Not until it has landed.
    press("ArrowRight");
    await settle();
    expect(count()).toBe("2 / 3");

    await finishAll();
    press("ArrowRight");
    await settle();
    expect(count()).toBe("3 / 3");
    expect(controls.getByRole("img", { name: "Image 3 of 3" })).toBeTruthy();
    expect(document.querySelector<HTMLButtonElement>(".viewer-next")!.hidden).toBe(true);
    expect(thumbs[2]!.hasAttribute("data-viewer-source")).toBe(true);
    expect(thumbs[1]!.hasAttribute("data-viewer-source")).toBe(false);
    const fadeIn = pictureMoves().at(-2)!;
    expect(fadeIn.keyframes).toEqual([{ opacity: 0 }, { opacity: 1 }]);

    press("ArrowRight");
    await settle();
    expect(count()).toBe("3 / 3");
    press("ArrowLeft");
    await settle();
    press("ArrowLeft");
    await settle();
    expect(count()).toBe("1 / 3");
    expect(document.querySelector<HTMLButtonElement>(".viewer-prev")!.hidden).toBe(true);

    fireEvent.click(controls.getByRole("button", { name: "Next image" }));
    await settle();
    expect(count()).toBe("2 / 3");
    expect(screen.getByRole("dialog")).toBeTruthy();
    await finishAll();

    // Its thumbnail scrolled away: it fades and shrinks a little where it is.
    covered = true;
    played = [];
    press("Escape");
    const [gone] = pictureMoves();
    expect(gone!.keyframes.at(-1)).toMatchObject({ opacity: 0 });
    expect(gone!.keyframes.at(-1)!.transform).toMatch(/scale\(0\.96, 0\.96\)/);
    await finishAll();
    expect(document.activeElement).toBe(thumbs[1]);
  });

  it("passes over a picture that will not decode when stepping", async () => {
    Object.defineProperty(HTMLImageElement.prototype, "naturalWidth", {
      configurable: true,
      get(this: HTMLImageElement) {
        return this.src.includes("broken") ? 0 : 1600;
      },
    });
    try {
      await openImageViewer({ sources: ["one.png", "broken.png", "three.png", "broken-too.png"], index: 0, thumb: () => undefined });
      await finishAll();
      const count = () => document.querySelector(".viewer-count")!.textContent;
      press("ArrowRight");
      await settle();
      expect(count()).toBe("3 / 4");
      expect(document.querySelector<HTMLElement>(".viewer-picture")!.style.width).not.toBe("0px");
      // Nothing after it decodes: it stays where it is.
      press("ArrowRight");
      await settle();
      expect(count()).toBe("3 / 4");
      press("ArrowLeft");
      await settle();
      expect(count()).toBe("1 / 4");
    } finally {
      Object.defineProperty(HTMLImageElement.prototype, "naturalWidth", { configurable: true, get: () => 1600 });
    }
  });

  it("closes from the backdrop, the picture and the close button", async () => {
    for (const target of [".viewer-scrim", ".viewer-picture img", ".viewer-close"]) {
      await openChat(1);
      await finishAll();
      fireEvent.click(document.querySelector(target)!);
      await finishAll();
      expect(screen.queryByRole("dialog"), target).toBeNull();
      cleanup();
    }
  });

  it("keeps Tab inside and holds the window's shortcuts back", async () => {
    const { controls } = await openChat(3, 1);
    await finishAll();
    const [close, prev, next] = ["Close", "Previous image", "Next image"].map((name) =>
      controls.getByRole("button", { name }),
    );
    press("Tab");
    expect(document.activeElement).toBe(prev);
    press("Tab");
    expect(document.activeElement).toBe(next);
    press("Tab");
    expect(document.activeElement).toBe(close);
    press("Tab", { shiftKey: true });
    expect(document.activeElement).toBe(next);

    const shortcut = vi.fn();
    window.addEventListener("keydown", shortcut);
    press("w", { ctrlKey: true });
    window.removeEventListener("keydown", shortcut);
    expect(shortcut).not.toHaveBeenCalled();
  });

  it("hands focus to the other arrow when the focused one hides at the end", async () => {
    const { controls } = await openChat(3, 1);
    await finishAll();
    const next = controls.getByRole("button", { name: "Next image" });
    next.focus();
    fireEvent.click(next);
    await settle();
    expect(document.activeElement).toBe(controls.getByRole("button", { name: "Previous image" }));
  });

  it("only fades with reduced motion", async () => {
    reduce = true;
    await openChat(1);
    await finishAll();
    press("Escape");
    await finishAll();
    expect(played.length).toBeGreaterThan(0);
    for (const animation of played) {
      for (const frame of animation.keyframes) expect(Object.keys(frame)).toEqual(["opacity"]);
    }
  });

  it("goes back the way it came when closed while still opening", async () => {
    await openChat(1);
    const opening = [...played];
    press("Escape");
    expect(opening.every((animation) => animation.reversed)).toBe(true);
    await finishAll();
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("keeps a picture its thumbnail crops from stretching on the way", async () => {
    thumbSize = { w: 192, h: 96 };
    await openChat(1);
    const inner = played.find((p) => p.el instanceof HTMLImageElement)!;
    expect(inner.keyframes).toHaveLength(17);
    expect(inner.keyframes[0]!.offset).toBe(0);
    expect(inner.keyframes[0]!.transform).toMatch(/^scale\(1, 1\.12\d*\)$/);
    expect(inner.keyframes.at(-1)).toMatchObject({ offset: 1, transform: "scale(1, 1)" });
    expect(inner.options.easing).toBe(pictureMoves()[0]!.options.easing);
  });
});
