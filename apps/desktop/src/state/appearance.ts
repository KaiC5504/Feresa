import { createSignal } from "solid-js";
import { loadFonts } from "../styles/loadFonts";
import { zoomedTo } from "../ui/pixelRatio";
import { readStored, writeStored } from "./stored";

/** Where the owner picks a font and a size. The chat's font is the whole window's, its size only the chat's. */
export type Part = "chat" | "code" | "terminal";
export type Look = Record<Part, { font: string; size: number }> & { zoom: number };

const MONO = ["Geist Mono", "JetBrains Mono", "Cascadia Code", "Commit Mono", "IBM Plex Mono", "Monaspace Neon"];
export const FONTS: Record<Part, string[]> = {
  chat: ["Geist", "Inter", "IBM Plex Sans", "Mona Sans", "DM Sans", "Segoe UI"],
  code: MONO,
  terminal: MONO,
};
export const SIZES: Record<Part, { least: number; most: number }> = {
  chat: { least: 12, most: 20 },
  code: { least: 10, most: 20 },
  terminal: { least: 10, most: 20 },
};
const SIZE_STEP = 0.5;
export const ZOOMS = [0.67, 0.75, 0.8, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2];

/** As `styles/tokens.css` has them. */
export const USUAL: Look = {
  chat: { font: "Geist", size: 14 },
  code: { font: "Geist Mono", size: 12.5 },
  terminal: { font: "Geist Mono", size: 12.5 },
  zoom: 1,
};
const PARTS = ["chat", "code", "terminal"] as const;
const TOKENS: Record<Part, { font: string; size: string }> = {
  chat: { font: "--font-ui", size: "--fs-chat" },
  code: { font: "--font-code", size: "--fs-code" },
  terminal: { font: "--font-terminal", size: "--fs-terminal" },
};

const KEY = "feresa.appearance";

/** With Geist behind it, for the letters it lacks. */
export const stackOf = (part: Part, font: string) =>
  part === "chat" ? `"${font}", "Geist", system-ui, sans-serif` : `"${font}", "Geist Mono", ui-monospace, monospace`;

const within = (part: Part, size: number) => Math.min(SIZES[part].most, Math.max(SIZES[part].least, size));

/** What was kept, without what this version does not have. */
function read(): Look {
  const kept = readStored<Partial<Look>>(KEY, {});
  const part = (name: Part) => {
    const { font, size } = { ...USUAL[name], ...kept[name] };
    return {
      font: FONTS[name].includes(font) ? font : USUAL[name].font,
      size: Number.isFinite(size) ? within(name, size) : USUAL[name].size,
    };
  };
  const zoom = kept.zoom ?? USUAL.zoom;
  return { chat: part("chat"), code: part("code"), terminal: part("terminal"), zoom: ZOOMS.includes(zoom) ? zoom : USUAL.zoom };
}

export type Appearance = ReturnType<typeof createAppearance>;

/** The fonts, text sizes and zoom of this window, kept on this device. `zoomWindow` is the shell's. */
export function createAppearance(zoomWindow?: (factor: number) => Promise<void>) {
  const [look, setLook] = createSignal(read());

  function dress() {
    const { style } = document.documentElement;
    for (const part of PARTS) {
      const { font, size } = look()[part];
      const usual = USUAL[part];
      const { font: fontToken, size: sizeToken } = TOKENS[part];
      if (font === usual.font) style.removeProperty(fontToken);
      else style.setProperty(fontToken, stackOf(part, font));
      if (size === usual.size) style.removeProperty(sizeToken);
      else style.setProperty(sizeToken, `${size}px`);
    }
  }

  async function zoomTo(factor: number) {
    zoomedTo(factor);
    await zoomWindow?.(factor).catch((error: unknown) => {
      zoomedTo(USUAL.zoom);
      console.error("the window could not be zoomed:", error);
    });
  }

  const fonts = () => PARTS.map((part) => look()[part].font);

  function change(next: Look) {
    const before = look();
    setLook(next);
    writeStored(KEY, JSON.stringify(next) === JSON.stringify(USUAL) ? undefined : JSON.stringify(next));
    if (next.zoom !== before.zoom) void zoomTo(next.zoom);
    if (PARTS.every((part) => next[part].font === before[part].font)) dress();
    else void loadFonts(fonts()).then(dress);
  }

  return {
    look,
    isUsual: () => JSON.stringify(look()) === JSON.stringify(USUAL),
    setFont: (part: Part, font: string) => change({ ...look(), [part]: { ...look()[part], font } }),
    stepSize(part: Part, by: 1 | -1) {
      const { font, size } = look()[part];
      change({ ...look(), [part]: { font, size: within(part, size + by * SIZE_STEP) } });
    },
    zoom(to: "in" | "out" | "usual") {
      const at = ZOOMS.indexOf(look().zoom);
      const zoom = to === "usual" ? USUAL.zoom : ZOOMS[at + (to === "in" ? 1 : -1)];
      if (zoom !== undefined && zoom !== look().zoom) change({ ...look(), zoom });
    },
    reset: () => change(USUAL),
    /** Before the first paint, so that nothing changes its font or size on the screen. */
    async begin() {
      dress();
      // At 100 % too: Chromium keeps the zoom from before when the interface loads again.
      await Promise.all([loadFonts(fonts()), zoomTo(look().zoom)]);
    },
  };
}
