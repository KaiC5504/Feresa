import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { type Browser, type BrowserContextOptions, chromium, type Page } from "playwright-core";
import { preview, type PreviewServer } from "vite";
import { afterAll, beforeAll, describe, expect, it, onTestFinished } from "vitest";
import type { FakeConnection } from "../../src/client/fake";

const SCALES = [1, 1.25, 1.5, 1.75];
const WINDOWS = [
  { width: 1440, height: 900 },
  { width: 960, height: 600 },
];
const root = join(import.meta.dirname, "../..");
const shots = join(import.meta.dirname, "shots");

let server: PreviewServer;
let browser: Browser;
let url: string;

beforeAll(async () => {
  server = await preview({ root, logLevel: "silent", preview: { host: "127.0.0.1", port: 0 } });
  url = server.resolvedUrls?.local[0] ?? "";
  browser = await chromium.launch({ channel: "chrome", headless: true, ignoreDefaultArgs: ["--hide-scrollbars"] });
  mkdirSync(shots, { recursive: true });
});

afterAll(async () => {
  await browser?.close();
  await server?.close();
});

type Win = { feresaFake: FakeConnection };

async function open(from: Browser, options: BrowserContextOptions): Promise<Page> {
  const context = await from.newContext(options);
  const page = await context.newPage();
  await page.goto(url);
  await page.locator(".sidebar-row").first().waitFor();
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  await page.evaluate(() =>
    (window as unknown as Win).feresaFake.request("phone.set_push_key", { path: "C:\\AuthKey_AB12CD34EF.p8" }),
  );
  await page.getByRole("button", { name: "Devices", exact: true }).click();
  await page.getByRole("button", { name: /^(Open|Set up) / }).first().click();
  await page.locator(".phone-code").waitFor();
  return page;
}

/** What reaches past the page or is cut off in it, and how far each icon is from its button's middle. */
const layout = (page: Page) =>
  page.evaluate(() => {
    const area = document.querySelector<HTMLElement>(".phone-page")!;
    const cards = [...area.querySelectorAll<HTMLElement>(".card")];
    const ownText = (e: Element) => [...e.childNodes].some((n) => n.nodeType === Node.TEXT_NODE && n.textContent?.trim());
    const middle = (el: Element) => {
      const r = el.getBoundingClientRect();
      return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
    };
    return {
      sideways: area.scrollWidth > area.clientWidth,
      outside: cards.flatMap((card) => {
        const box = card.getBoundingClientRect();
        return [...card.querySelectorAll("p, small, span, button, input")]
          .filter((e) => e.closest(".phone-said") === null)
          .filter((e) => e.getBoundingClientRect().right > box.right || e.getBoundingClientRect().left < box.left)
          .map((e) => e.textContent);
      }),
      cut: [...area.querySelectorAll<HTMLElement>("*")]
        .filter((e) => ownText(e) && e.scrollWidth > e.clientWidth + 1 && getComputedStyle(e).display !== "inline")
        .filter((e) => e.closest("[data-truncate], .phone-said") === null)
        .map((e) => e.textContent),
      icons: [...document.querySelectorAll(".sidebar-strip button")].map((button) => {
        const [a, i] = [middle(button), middle(button.querySelector("svg")!)];
        return Math.max(Math.abs(a.x - i.x), Math.abs(a.y - i.y));
      }),
      card: document.querySelector(".phone-add")!.getBoundingClientRect().height,
    };
  });

/** How many pixels of the code are neither its dark nor its light. */
async function blurred(page: Page): Promise<number> {
  const shot = (await page.screenshot()).toString("base64");
  return page.evaluate(async (shot) => {
    const image = new Image();
    image.src = `data:image/png;base64,${shot}`;
    await image.decode();
    const canvas = document.createElement("canvas");
    canvas.width = image.width;
    canvas.height = image.height;
    const pen = canvas.getContext("2d")!;
    pen.drawImage(image, 0, 0);
    const box = document.querySelector(".phone-code svg")!.getBoundingClientRect();
    const [left, top, width] = [box.left, box.top, box.width].map((edge) => Math.round(edge * devicePixelRatio)) as [number, number, number];
    // Without most of the white around it, where the rounded corners of its square are.
    const rim = Math.round(width / 30);
    const { data } = pen.getImageData(left + rim, top + rim, width - 2 * rim, width - 2 * rim);
    let between = 0;
    for (let i = 0; i < data.length; i += 4) if (data[i] !== 0x11 && data[i] !== 0xff) between++;
    return between;
  }, shot);
}

describe.each(SCALES)("the phone page at display scale %s", (scale) => {
  it.each(WINDOWS)("nothing_is_cut_off_in_a_window_of_$width", async (viewport) => {
    const page = await open(browser, { viewport, deviceScaleFactor: scale });
    const code = await layout(page);
    await page.screenshot({ path: join(shots, `phone-code-${viewport.width}@${scale}x.png`) });
    await page.evaluate(() => (window as unknown as Win).feresaFake.phoneScans());
    await page.locator(".phone-code").waitFor({ state: "detached" });
    const paired = await layout(page);
    await page.screenshot({ path: join(shots, `phone-paired-${viewport.width}@${scale}x.png`) });
    for (const found of [code, paired]) {
      expect(found.sideways).toBe(false);
      expect(found.outside).toEqual([]);
      expect(found.cut).toEqual([]);
      for (const off of found.icons) expect(off).toBeLessThanOrEqual(0.5);
    }
    expect(paired.card).toBe(code.card);
    await page.context().close();
  });

  it("every_module_of_a_code_is_sharp_and_as_wide_as_the_next", async () => {
    // Chrome's own display scale, as Windows sets it: an emulated one draws between device pixels.
    const scaled = await chromium.launch({
      channel: "chrome",
      headless: true,
      args: [`--force-device-scale-factor=${scale}`, "--window-size=1440,1000"],
    });
    onTestFinished(() => scaled.close());
    const page = await open(scaled, { viewport: null });
    for (const size of [41, 49, 53, 57, 61]) {
      await page.evaluate((size) => {
        const modules = Array.from({ length: size * size }, (_, i) => String((i * 7 + Math.floor(i / size)) % 2)).join("");
        (window as unknown as Win).feresaFake.emit("phone.changed", {
          phones: [],
          code: { size, modules, expires_ms: Date.now() + 60_000 },
        });
      }, size);
      const drawn = page.locator(`.phone-code svg[viewBox$=" ${size + 8} ${size + 8}"]`);
      await drawn.waitFor();
      const width = await drawn.evaluate((svg) => svg.getBoundingClientRect().width);
      const each = (width * scale) / (size + 8);
      expect(Math.abs(each - Math.round(each)), `${size}`).toBeLessThan(0.01);
      expect(await blurred(page), `${size}`).toBe(0);
    }
  });
});
