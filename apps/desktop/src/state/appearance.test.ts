import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { screenRatio } from "../ui/pixelRatio";
import { createAppearance, FONTS, SIZES, USUAL } from "./appearance";

const token = (name: string) => document.documentElement.style.getPropertyValue(name);
const kept = () => JSON.parse(localStorage.getItem("feresa.appearance") ?? "null");

beforeEach(() => localStorage.clear());
afterEach(() => createAppearance().reset());

describe("appearance", () => {
  it("has the sizes and fonts of tokens.css as its own", () => {
    const tokens = readFileSync(join(__dirname, "../styles/tokens.css"), "utf8");
    expect(tokens).toContain(`--fs-chat: ${USUAL.chat.size}px;`);
    expect(tokens).toContain(`--fs-code: ${USUAL.code.size}px;`);
    expect(tokens).toContain(`--fs-terminal: ${USUAL.terminal.size}px;`);
    expect(tokens).toContain(`--font-ui: "${USUAL.chat.font}",`);
    expect(tokens).toContain(`--font-code: "${USUAL.code.font}",`);
    expect(tokens).toContain(`--font-terminal: "${USUAL.terminal.font}",`);
  });

  it("offers only fonts that Feresa brings, and Segoe UI", () => {
    const fitted = readFileSync(join(__dirname, "../styles/fitted.css"), "utf8");
    for (const font of new Set(Object.values(FONTS).flat())) {
      if (font !== "Segoe UI") expect(fitted).toContain(`font-family: "${font}";`);
    }
  });

  it("puts a font and a size to use, and has them again at the next start", async () => {
    const appearance = createAppearance();
    appearance.setFont("code", "JetBrains Mono");
    appearance.stepSize("chat", 1);
    await vi.waitFor(() => expect(token("--font-code")).toBe('"JetBrains Mono", "Geist Mono", ui-monospace, monospace'));
    expect(token("--fs-chat")).toBe("14.5px");
    expect(token("--font-terminal")).toBe("");

    document.documentElement.removeAttribute("style");
    await createAppearance().begin();
    expect(token("--font-code")).toContain("JetBrains Mono");
    expect(token("--fs-chat")).toBe("14.5px");
  });

  it("stops at the smallest and the largest size", () => {
    const appearance = createAppearance();
    for (let i = 0; i < 40; i++) appearance.stepSize("terminal", 1);
    expect(appearance.look().terminal.size).toBe(SIZES.terminal.most);
    for (let i = 0; i < 40; i++) appearance.stepSize("terminal", -1);
    expect(appearance.look().terminal.size).toBe(SIZES.terminal.least);
  });

  it("zooms the window in steps, and tells what the screen has without them", async () => {
    const zoomWindow = vi.fn(async () => {});
    const appearance = createAppearance(zoomWindow);
    appearance.zoom("in");
    appearance.zoom("in");
    expect(zoomWindow.mock.calls).toEqual([[1.1], [1.25]]);
    expect(screenRatio()).toBeCloseTo(window.devicePixelRatio / 1.25);
    appearance.zoom("usual");
    expect(zoomWindow).toHaveBeenLastCalledWith(1);
    for (let i = 0; i < 20; i++) appearance.zoom("out");
    expect(appearance.look().zoom).toBe(0.67);

    const next = vi.fn(async () => {});
    await createAppearance(next).begin();
    expect(next).toHaveBeenCalledWith(0.67);
  });

  it("starts although the window cannot be zoomed", async () => {
    localStorage.setItem("feresa.appearance", JSON.stringify({ zoom: 1.5 }));
    const said = vi.spyOn(console, "error").mockImplementation(() => {});
    await createAppearance(() => Promise.reject(new Error("no such command"))).begin();
    expect(said).toHaveBeenCalled();
    said.mockRestore();
  });

  it("leaves nothing behind once all is as it came", () => {
    const appearance = createAppearance();
    appearance.stepSize("code", 1);
    expect(appearance.isUsual()).toBe(false);
    expect(kept()).not.toBeNull();
    appearance.reset();
    expect(appearance.isUsual()).toBe(true);
    expect(kept()).toBeNull();
    expect(token("--fs-code")).toBe("");
  });

  it("goes back to its own where what was kept makes no sense", () => {
    localStorage.setItem("feresa.appearance", JSON.stringify({ chat: { font: "Wingdings", size: 900 }, code: null, terminal: { size: "big" }, zoom: 7 }));
    expect(createAppearance().look()).toEqual({ ...USUAL, chat: { font: "Geist", size: SIZES.chat.most } });
  });
});
