import { afterEach, describe, expect, it } from "vitest";
import { keepSliderLength } from "./sliderLength";

const TRACK = 500;
let stop = () => {};

/** A slider as xterm's scrollbar holds it, in a strip `TRACK` px tall. */
function slider(top: number, height: number) {
  const strip = document.createElement("div");
  Object.defineProperty(strip, "clientHeight", { value: TRACK });
  const element = document.createElement("div");
  element.style.top = `${top}px`;
  element.style.height = `${height}px`;
  strip.append(element);
  stop = keepSliderLength(element, 42);
  return element;
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
const box = (element: HTMLElement) => ({ top: parseFloat(element.style.top), height: parseFloat(element.style.height) });

afterEach(() => stop());

describe("keepSliderLength", () => {
  it("stretches a short slider and keeps it at the ends of the strip", async () => {
    const element = slider(0, 20);
    expect(box(element)).toEqual({ top: 0, height: 42 });
    element.style.top = `${TRACK - 20}px`;
    await settle();
    expect(box(element)).toEqual({ top: TRACK - 42, height: 42 });
  });

  it("moves a stretched slider in step with xterm's", async () => {
    const element = slider(0, 20);
    element.style.top = "240px";
    await settle();
    expect(box(element)).toEqual({ top: expect.closeTo((240 * (TRACK - 42)) / (TRACK - 20), 3), height: 42 });
  });

  it("leaves a slider that is long enough as xterm placed it", async () => {
    const element = slider(100, 20);
    element.style.height = "200px";
    await settle();
    expect(box(element)).toEqual({ top: 100, height: 200 });
  });
});
