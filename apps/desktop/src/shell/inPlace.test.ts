import { afterEach, expect, it, vi } from "vitest";
import { begin, swapInterface } from "./inPlace";

afterEach(() => vi.unstubAllGlobals());

it("ends an interface that started when the window's program fails after it", async () => {
  const html = `<script type="module" src="/assets/own.js"></script>`;
  document.head.innerHTML = html;
  document.body.innerHTML = `<div id="root"></div>`;
  vi.stubGlobal("fetch", async () => new Response(html));
  vi.spyOn(console, "error").mockImplementation(() => {});
  let running = 0;
  const start = async () => {
    running++;
    setTimeout(() => (globalThis as { feresaInterface?: { shows?: () => void } }).feresaInterface?.shows?.());
    return () => void running--;
  };
  begin(start, () => async () => undefined);
  await vi.waitFor(() => expect(running).toBe(1));

  const swapped = vi.fn(async (shows: boolean) => {
    if (shows) throw new Error("The new Feresa did not stay up.");
  });
  const nothing = async () => {};
  await swapInterface({ picture: async () => undefined, hold: nothing, listens: nothing, takeIn: nothing, swapped }, nothing);

  expect(swapped.mock.calls).toEqual([[true], [false]]);
  expect(running).toBe(1);
});
