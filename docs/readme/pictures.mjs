// Takes the README's pictures, with the made-up work of scene.ts: node docs/readme/pictures.mjs [picture ...]
// The iPhone's come from `python scripts/mac.py sim home chat question`, run before it.
import { readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const here = import.meta.dirname;
const repo = resolve(here, "../..");
const root = join(repo, "apps/desktop");
const from = createRequire(join(root, "package.json"));
const load = (name) => import(pathToFileURL(from.resolve(name)).href);
const { chromium } = from("playwright-core");
const { createServer } = await load("vite");

const phones = join(repo, "ios/build");

const scene = {
  name: "readme-scene",
  enforce: "pre",
  resolveId: (id, importer) => (id === "./dev/fixtures" && importer?.endsWith("/src/main.tsx") ? join(here, "scene.ts") : null),
};
const server = await createServer({
  root,
  logLevel: "error",
  plugins: [scene],
  server: { host: "127.0.0.1", port: 0, strictPort: false, hmr: false, fs: { allow: [repo] } },
});
await server.listen();
const browser = await chromium.launch({ channel: "chrome", headless: true });

async function open(width, height) {
  const page = await browser.newPage({ viewport: { width, height }, deviceScaleFactor: 2 });
  page.setDefaultTimeout(10_000);
  page.on("pageerror", (error) => console.error(String(error)));
  await page.goto(server.resolvedUrls.local[0]);
  await page.locator(".sidebar-row").first().waitFor();
  return page;
}
const settle = (page) => page.waitForTimeout(1500);
const dataUrl = (bytes) => `data:image/png;base64,${bytes.toString("base64")}`;
const phone = (name) => dataUrl(readFileSync(join(phones, `${name}.png`)));

/**
 * Draws the layers on a see-through canvas and saves it as `<name>.webp`. Each has its picture, its place
 * and its corners; `rim` is the black edge of a phone around it.
 */
async function save(name, width, height, layers) {
  const page = await browser.newPage();
  const made = await page.evaluate(
    async ({ width, height, layers }) => {
      const canvas = Object.assign(document.createElement("canvas"), { width, height });
      const to = canvas.getContext("2d");
      to.imageSmoothingQuality = "high";
      const shape = (x, y, w, h, round) => {
        to.beginPath();
        to.roundRect(x, y, w, h, round);
      };
      for (const { src, x, y, w, round, rim = 0 } of layers) {
        const image = Object.assign(new Image(), { src });
        await image.decode();
        const h = (w * image.height) / image.width;
        if (rim > 0) {
          to.save();
          to.shadowColor = "#0009";
          to.shadowBlur = 3 * rim;
          to.shadowOffsetY = rim;
          shape(x - rim, y - rim, w + 2 * rim, h + 2 * rim, round + rim);
          to.fillStyle = "#050505";
          to.fill();
          to.restore();
          to.strokeStyle = "#5a5a5a";
          to.lineWidth = 3;
          to.stroke();
        }
        to.save();
        shape(x, y, w, h, round);
        to.clip();
        to.drawImage(image, x, y, w, h);
        to.restore();
        if (rim === 0) {
          shape(x + 1, y + 1, w - 2, h - 2, round - 1);
          to.strokeStyle = "#ffffff2e";
          to.lineWidth = 2;
          to.stroke();
        }
      }
      return canvas.toDataURL("image/webp", 0.93);
    },
    { width, height, layers },
  );
  writeFileSync(join(here, `${name}.webp`), Buffer.from(made.split(",")[1], "base64"));
  console.log(name);
}

async function taken(page) {
  await settle(page);
  return dataUrl(await page.screenshot());
}
// At the size it was taken, since drawing it a little smaller blurs the text.
const single = async (name, page) => save(name, 1664, 1040, [{ src: await taken(page), x: 0, y: 0, w: 1664, round: 25 }]);
const session = (page, title) => page.locator(".sidebar-row", { hasText: title }).first().click();

const press = (page, name) => page.getByRole("button", { name, exact: true }).first().click();

/** A smaller window without its sidebar, which keeps the text readable at half a README's width. */
async function alone(title) {
  const page = await open(832, 520);
  if (title !== undefined) await session(page, title);
  return page;
}
const noSidebar = (page) => page.keyboard.press("Control+b");

const pictures = {
  async logo() {
    // Without the room the icon keeps around the drawing, which reads as a gap above the name.
    const logo = readFileSync(join(repo, "docs/icon/feresa-logo.svg"), "utf8").replace(/viewBox="[^"]*" width="\d+" height="\d+"/, 'viewBox="0 7 48 33"');
    writeFileSync(join(here, "logo-black.svg"), logo);
    writeFileSync(join(here, "logo-white.svg"), logo.replaceAll('"#111"', '"#fff"'));
  },
  async hero() {
    const page = await open(1440, 900);
    await session(page, "Keep the cart");
    // The phone covers the panel's load readings whole, and there is room below for its shadow.
    await save("hero", 2880, 2016, [
      { src: await taken(page), x: 0, y: 0, w: 2880, round: 38 },
      { src: phone("home"), x: 2220, y: 660, w: 564, round: 82, rim: 17 },
    ]);
  },
  async iphone() {
    const layers = ["home", "chat", "question"].map((name, i) => ({ src: phone(name), x: 195 + i * 930, y: 105, w: 750, round: 108, rim: 24 }));
    await save("iphone", 3000, 1905, layers);
  },
  async question() {
    const page = await alone("Sign in with a passkey");
    await noSidebar(page);
    await single("question", page);
  },
  async changes() {
    const page = await alone("Load photos faster");
    await page.getByRole("button", { name: /^Review changes/ }).click();
    await noSidebar(page);
    await single("changes", page);
  },
  async browser() {
    const page = await alone("Size guide");
    await press(page, "New tab");
    await page.getByRole("menuitem", { name: "Browser" }).click();
    await page.getByRole("combobox", { name: "Address" }).fill("http://localhost:5173/");
    await page.keyboard.press("Enter");
    await noSidebar(page);
    await settle(page);
    await page.evaluate(() => {
      const shell = window.feresaBrowser;
      const [, id, url] = shell.calls.findLast(([name]) => name === "open" || name === "go");
      shell.emit.state({ id, url, title: "Kite Shop", loading: false, can_go_back: false, can_go_forward: false, zoom: 1, full_screen: false, gone: false });
    });
    // The app draws the page itself there, which a plain Chrome has nothing for.
    await page.locator(".page-area").first().evaluate((area, html) => {
      const frame = Object.assign(document.createElement("iframe"), { srcdoc: html });
      frame.style.cssText = "position:absolute;inset:0;width:100%;height:100%;border:0;z-index:5";
      area.append(frame);
    }, readFileSync(join(here, "shop.html"), "utf8"));
    await single("browser", page);
  },
  async issues() {
    const page = await alone();
    await press(page, "GitHub");
    await noSidebar(page);
    await single("issues", page);
  },
  async devices() {
    const page = await alone();
    await press(page, "Devices");
    await noSidebar(page);
    await single("devices", page);
  },
};

const only = process.argv.slice(2);
const names = Object.keys(pictures).filter((name) => only.length === 0 || only.includes(name));
try {
  const done = await Promise.allSettled(names.map((name) => pictures[name]()));
  for (const [i, { reason }] of done.entries()) {
    if (reason === undefined) continue;
    console.error(`${names[i]}: ${reason.message}`);
    process.exitCode = 1;
  }
} finally {
  await browser.close();
  await server.close();
}
