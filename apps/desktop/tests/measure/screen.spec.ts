import { join } from "node:path";
import { type Browser, chromium, type Page } from "playwright-core";
import { preview, type PreviewServer } from "vite";
import { afterAll, beforeAll, expect, it } from "vitest";
import type { FakeScreens } from "../../src/dev/fakeScreens";

const root = join(import.meta.dirname, "../..");
const shots = join(import.meta.dirname, "shots");
type Shell = { feresaScreens: FakeScreens };

let server: PreviewServer;
let browser: Browser;
let page: Page;
const told: string[] = [];

beforeAll(async () => {
  server = await preview({ root, logLevel: "silent", preview: { host: "127.0.0.1", port: 0 } });
  browser = await chromium.launch({ channel: "chrome", headless: true, args: ["--mute-audio"] });
  const context = await browser.newContext({ viewport: { width: 1600, height: 1000 }, screen: { width: 1920, height: 1200 } });
  page = await context.newPage();
  page.on("console", (message) => ["warning", "error"].includes(message.type()) && told.push(message.text()));
  await page.addInitScript(() => {
    const { addModule } = AudioWorklet.prototype;
    AudioWorklet.prototype.addModule = function (url, options) {
      Object.assign(window, { soundFrom: url });
      return addModule.call(this, url, options);
    };
  });
  page.on("pageerror", (error) => told.push(error.stack ?? String(error)));
  await page.goto(server.resolvedUrls!.local[0]!);
  await page.locator(".sidebar-row").first().waitFor();
});

afterAll(async () => {
  await browser?.close();
  await server?.close();
});

const asks = (kind: string) => page.evaluate((kind) => (window as unknown as Shell).feresaScreens.asks.filter(({ ask }) => ask === kind), kind);
const way = (to: FakeScreens["way"]) => page.evaluate((to) => void ((window as unknown as Shell).feresaScreens.way = to), to);
const shot = (name: string) => page.screenshot({ path: join(shots, `screen-${name}.png`) });
const tap = async (name: string) => {
  await page.getByRole("button", { name: "New tab" }).click();
  await page.getByRole("menuitem", { name: "Devices" }).hover();
  await page.getByRole("menuitem", { name }).click();
};

it("sets a computer up, shows its screen as it is, and tells of every picture", async () => {
  await way("not_set_up");
  await tap("Laptop");
  await page.getByRole("button", { name: "Set up on Laptop" }).waitFor();
  await shot("not-set-up");
  await page.getByRole("button", { name: "Set up on Laptop" }).click();
  await page.getByText("Say yes to Windows there").waitFor();
  await shot("setting-up");
  await page.locator(".screen-over").waitFor({ state: "detached" });
  expect((await asks("start")).at(-1)).toMatchObject({ width: 1920, height: 1200, own_screen: false });

  await page.waitForTimeout(400);
  await shot("shows");
  const [red, green, blue] = await page.evaluate(() => {
    const canvas = document.querySelector<HTMLCanvasElement>(".screen-stage > canvas")!;
    return [...canvas.getContext("2d")!.getImageData(4, 4, 1, 1).data];
  });
  // The top left of the fake's desktop is #16324a.
  expect(Math.max(Math.abs(red! - 0x16), Math.abs(green! - 0x32), Math.abs(blue! - 0x4a))).toBeLessThan(8);

  const box = (await page.locator(".screen-stage > canvas").boundingBox())!;
  const stage = (await page.locator(".screen-stage").boundingBox())!;
  expect(box.width / box.height).toBeCloseTo(1.6, 2);
  expect(Math.min(Math.abs(box.width - stage.width), Math.abs(box.height - stage.height))).toBeLessThan(1);

  const before = (await asks("shown")).length;
  await page.waitForTimeout(1_000);
  const shown = (await asks("shown")).slice(before).map((one) => (one.ask === "shown" ? one.seq : 0));
  console.log(`pictures shown in a second: ${shown.length}`);
  expect(shown.length).toBeGreaterThan(10);
  expect(shown.every((seq, i) => i === 0 || seq === shown[i - 1]! + 1)).toBe(true);
});

it("brings the buttons up at the bottom edge, clear of the taskbar there", async () => {
  const pill = page.locator(".screen-pill");
  const stage = (await page.locator(".screen-stage").boundingBox())!;
  const [middle, bottom] = [stage.x + stage.width / 2, stage.y + stage.height];
  await page.mouse.move(middle, stage.y + 200);
  await page.waitForFunction(() => getComputedStyle(document.querySelector(".screen-pill")!).opacity === "0");
  await page.mouse.move(middle, bottom - 30);
  await page.waitForTimeout(700);
  expect(await pill.evaluate((one) => getComputedStyle(one).opacity)).toBe("0");
  await page.mouse.move(middle, bottom - 4);
  await page.waitForFunction(() => getComputedStyle(document.querySelector(".screen-pill")!).opacity === "1");
  const box = (await pill.boundingBox())!;
  const under = (await page.locator(".screen-stage > canvas").boundingBox())!;
  expect(box.y >= under.y + under.height || box.y + box.height <= under.y + 0.95 * under.height).toBe(true);
  await page.waitForTimeout(450);
  await shot("buttons");
  await page.evaluate(() => (window as unknown as Shell).feresaScreens.tell({ told: "guarded", on: true }));
  await page.waitForTimeout(500);
  await shot("guarded");
  await page.getByRole("button", { name: "Show it in real size" }).click();
  await page.mouse.move(stage.x + stage.width - 2, bottom - 100);
  await page.waitForTimeout(100);
  const canvas = (await page.locator(".screen-stage > canvas").boundingBox())!;
  expect([canvas.width, canvas.height]).toEqual([1920, 1200]);
  expect(Math.abs(canvas.x + canvas.width - stage.x - stage.width)).toBeLessThan(3);
  await shot("real-size");
  expect((await asks("move")).at(-1)).toMatchObject({ x: expect.closeTo(1, 2), y: expect.closeTo(1 - 100 / stage.height, 2) });
});

it("plays its sound and has nothing to complain of", async () => {
  await page.evaluate(() => (window as unknown as Shell).feresaScreens.hush());
  await page.waitForFunction(() => "soundFrom" in window);
  // Only into memory, never to the speakers.
  const heard = await page.evaluate(async () => {
    const memory = new OfflineAudioContext(2, 4_800, 48_000);
    await memory.audioWorklet.addModule((window as unknown as { soundFrom: string }).soundFrom);
    const node = new AudioWorkletNode(memory, "screen-sound", { numberOfInputs: 0, outputChannelCount: [2] });
    node.connect(memory.destination);
    node.port.postMessage(Int16Array.from({ length: 2 * 2_400 }, (_, i) => (i % 2 === 0 ? 16_384 : -8_192)));
    await new Promise((done) => setTimeout(done, 200));
    const played = await memory.startRendering();
    return [0, 1].map((side) => played.getChannelData(side)[1_000]);
  });
  expect(heard).toEqual([0.5, -0.25]);
  await page.waitForTimeout(300);
  expect(told).toEqual([]);
});

it("says why it is out of reach over the last picture", async () => {
  await way("away");
  await page.evaluate(() => (window as unknown as Shell).feresaScreens.drop());
  await page.getByText("Laptop is out of reach").waitFor();
  await shot("away");
});
