// The window's own zoom and its fonts: what they change, and that web pages and pop-ups stay as they are and where they belong.

import { createServer } from "node:http";
import { join } from "node:path";
import { freePort, until } from "../../e2e-lib.mjs";
import { fail, target, withApp } from "../app.mjs";
import { inPage, press, reachMain } from "../main-process.mjs";

// The colour lies on the screen itself: a background of the whole page is drawn outside its screen too.
const PAGES = {
  "/": `<!doctype html><title>Home</title><style>html{background:rgb(200,10,30)}body::before{content:"";position:fixed;inset:0;z-index:-1;background:rgb(10,200,30)}</style><button id=open onclick="window.open('/popup', 'one', 'width=400,height=300')">Open</button>`,
  "/popup": "<!doctype html><title>Popup</title>",
  "/later": "<!doctype html><title>Later</title>",
};

export default async function zoom(says) {
  const port = await freePort();
  const server = createServer(({ url }, response) => response.writeHead(200, { "content-type": "text/html" }).end(PAGES[url] ?? "")).listen(port, "127.0.0.1");
  const site = `http://127.0.0.1:${port}`;
  try {
    await withApp(async (app) => {
      const main = await reachMain(app);
      await app.start();
      const { page } = app;
      const near = (what, is, wanted, slack = 0.01) => {
        if (!(Math.abs(is - wanted) <= slack)) fail(`${what} is ${is}, not ${wanted}`);
      };
      const when = (what, look) => until(what, 10_000, look, 50);
      const ofWindow = () => main((electron) => electron.BrowserWindow.getAllWindows()[0].webContents.getZoomFactor());
      const ofPage = (address) => main((electron, address) => globalThis.pageAt(address)?.getZoomFactor(), address);
      const zoomed = (wanted) => when(`the window at ${wanted}`, async () => Math.abs((await ofWindow()) - wanted) < 0.01);
      const look = () => page.evaluate(() => ({ ratio: devicePixelRatio, screen: screen.width, inner: innerWidth }));
      const chat = () => page.getByRole("tab").first().click();
      const tab = (name) => page.getByRole("tab", { name }).click();
      /** The page fills its place in the interface, to a pixel or two. */
      const fills = async (address, factor) => {
        const own = await ofPage(address);
        await when(`${address} to fill its place`, async () => {
          const area = await page.evaluate(() => document.querySelector(".web-page.is-front")?.getBoundingClientRect().width);
          return Math.abs(area * factor - (await inPage(main, address, "innerWidth")) * own) < 3;
        });
      };

      await app.addProject();
      await app.newSession();
      await app.say("hello");
      await page.locator(".chat-row").getByText("ok", { exact: true }).waitFor();
      await app.visit(`${site}/`, "Home");
      const home = `${site}/`;
      await fills(home, 1);
      const before = await look();

      await page.getByRole("combobox", { name: "Address" }).press("Control+Equal");
      await when("the page's own zoom", async () => (await ofPage(home)) > 1.05);
      near("the window with a page in front", await ofWindow(), 1);
      const own = await ofPage(home);
      says("Ctrl and plus zoom the web page while one is in front");

      await chat();
      const box = page.getByRole("textbox", { name: "Message" });
      for (const wanted of [1.1, 1.25, 1.5]) {
        await box.press("Control+Equal");
        await zoomed(wanted);
      }
      const after = await when("the interface to be larger", async () => ((now) => now.ratio > before.ratio * 1.49 && now)(await look()));
      near("its width", after.inner, before.inner / 1.5, 2);
      near("the screen's width", after.screen, before.screen);
      near("the page's own zoom", await ofPage(home), own);
      await tab("Home");
      await fills(home, 1.5);
      says("with the chat in front they zoom the window, and the web page keeps its own zoom and fills its place");

      await page.getByRole("button", { name: "Screen size" }).click();
      await page.getByRole("menuitemradio", { name: /Phone/ }).or(page.getByRole("menuitem", { name: /Phone/ })).first().click();
      await when("the phone's width", async () => (await inPage(main, home, "innerWidth * visualViewport.scale")) < 500);
      /** What is drawn in the corners of the phone's screen, its rounding left out. */
      const corners = async () => {
        const frame = await page.evaluate(() => {
          const { x, y, width, height } = document.querySelector(".web-page.is-front").getBoundingClientRect();
          return { x, y, width, height };
        });
        return main(async (electron, { x, y, width, height }) => {
          const contents = electron.BrowserWindow.getAllWindows()[0].webContents;
          const zoom = contents.getZoomFactor();
          const colour = async (left, top) => {
            const bits = (await contents.capturePage({ x: Math.round(left * zoom), y: Math.round(top * zoom), width: 4, height: 4 })).toBitmap();
            return [bits[2], bits[1], bits[0]];
          };
          const all = [];
          for (const i of [0.08, 0.92]) for (const j of [0.08, 0.92]) all.push(await colour(x + width * i, y + height * j));
          return all;
        }, frame);
      };
      let seen;
      const isGreen = ([red, green, blue]) => red < 60 && green > 170 && blue < 70;
      await when("the page to fill the phone's screen", async () => (seen = await corners()).every(isGreen)).catch((error) => fail(`${error.message}: its corners are ${JSON.stringify(seen)}`));
      await page.getByRole("button", { name: "Screen size" }).click();
      await page.getByRole("menuitemradio", { name: /Fit/ }).or(page.getByRole("menuitem", { name: /Fit/ })).first().click();
      await fills(home, 1.5);
      says("a page on a phone's screen fills that screen");

      await press(main, home, "#open");
      await page.getByRole("tab", { name: "Popup", selected: true }).waitFor();
      const place = await when("the pop-up's place", () =>
        main((electron) => {
          const shown = electron.BrowserWindow.getAllWindows()[0].contentView.children.find((one) => one.children.length && one.getVisible());
          return shown?.getBounds();
        }),
      );
      const room = await page.evaluate(() => {
        const { x, y, width, height } = document.querySelector(".page-area").getBoundingClientRect();
        return { x, y, width, height };
      });
      for (const side of ["x", "y", "width", "height"]) near(`the pop-up's ${side}`, place[side], room[side] * 1.5, 3);
      await app.visit(`${site}/later`, "Later");
      await when("a page opened since, at its site's zoom", async () => Math.abs((await ofPage(`${site}/later`)) - own) < 0.01);
      says("a pop-up and a page opened in a zoomed window lie right too");

      await page.getByRole("button", { name: "Appearance" }).click();
      const settings = page.getByRole("region", { name: "Appearance" });
      await settings.getByRole("radiogroup", { name: "Chat" }).getByText("Inter").click();
      await settings.getByRole("radiogroup", { name: "Terminal" }).getByText("Commit Mono").click();
      for (let i = 0; i < 4; i++) await settings.getByRole("button", { name: "Terminal text size: larger" }).click();
      await when("Inter", () => page.evaluate(() => getComputedStyle(document.body).fontFamily.replace(/"/g, "").startsWith("Inter")));
      await page.screenshot({ path: join(target, "appearance-150.png") });

      await page.reload();
      await page.locator(".sidebar-top").waitFor();
      await zoomed(1.5);
      if (!(await page.evaluate(() => getComputedStyle(document.body).fontFamily.replace(/"/g, "").startsWith("Inter")))) fail("the font is forgotten after a new start of the interface");
      near("the page's own zoom after a new start", await ofPage(home).catch(() => own), own);
      says("fonts and zoom are there again after a new start of the interface");

      await app.newTab("Terminal");
      await page.locator(".xterm-helper-textarea").waitFor();
      await page.screenshot({ path: join(target, "terminal-150.png") });
      await page.locator(".xterm-helper-textarea").press("Control+Digit0");
      await zoomed(1);
      near("the scale after Ctrl and 0", (await look()).ratio, before.ratio);
      says("Ctrl and 0 in a terminal bring the window back to 100 %");
    });
  } finally {
    server.close();
  }
}
