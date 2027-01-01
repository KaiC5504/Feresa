// A page muted or made quieter from its tab, measured where Windows plays it, and what it is remembered through.

import { patient, sleep, until } from "../../e2e-lib.mjs";
import { fail, withApp } from "../app.mjs";
import { reachMain } from "../main-process.mjs";
import { LOUD, loudness, site } from "../sound.mjs";
import { forget, installFor, withInterface, withProgram } from "../staging.mjs";

export default async function check(says) {
  const web = await site();
  try {
    await withApp(async (app) => {
      const { stage } = installFor(app);
      let main = await reachMain(app);
      app.isMute = false;
      await app.start();
      const { page } = app;
      const at = (name, host = "127.0.0.1") => `http://${host}:${web.port}/${name}`;
      const plays = async (what, share) => {
        let last;
        await until(`${what} at ${share * 100} %`, 15_000, () => Math.abs((last = loudness(app)) / LOUD - share) < 0.06, 100).catch((error) => fail(`${error.message}, but ${(last / LOUD) * 100} %`));
      };
      const listen = () => app.page.evaluate(() => window.feresaShell.listen("feresa://browser/state", (one) => ((window.told ??= {})[one.title] = one)));
      const holds = (title) => app.page.evaluate((title) => window.told[title]?.holds ?? "none", title);
      const speaker = (name) => app.page.locator(".tab", { hasText: name }).getByRole("button", { name: /^(Mute|Unmute) / });
      const card = () => app.page.locator(".volume-card");
      const volume = async (to) => {
        await app.page.getByRole("button", { name: "Browser menu" }).click();
        await app.page.getByRole("menu", { name: "Browser menu" }).getByRole("slider", { name: "Volume" }).fill(String(to));
        await app.page.keyboard.press("Escape");
      };
      await app.addProject();
      await app.newSession();
      await app.say("hello");
      await page.locator(".chat-row").getByText("ok", { exact: true }).waitFor();
      await listen();

      await app.visit(at("Late"), "Late");
      // Its document comes just as its sound is about to be captured, which loses that capture.
      await main((electron) => {
        for (const page of electron.webContents.getAllWebContents().filter((one) => one.getType() === "webview")) {
          const named = page.getMediaSourceId;
          page.getMediaSourceId = (...of) => {
            page.getMediaSourceId = named;
            const source = page.getMediaSourceId(...of);
            globalThis.lateAsked = true;
            return new Promise((resolve) => page.once("did-navigate", () => resolve(source)));
          };
        }
      });
      await volume(50);
      await until("the capture of a page still to come", 5_000, () => main(() => globalThis.lateAsked === true), 20);
      web.sendLate();
      await plays("a page made quieter while it loads", 0.5);
      if (await page.getByText("The sound of the page did not change").isVisible()) fail("a page made quieter while it loads shows an error");
      await page.locator(".tab", { hasText: "Late" }).getByRole("button", { name: /^Close / }).click();
      await page.locator(".tab", { hasText: "Late" }).waitFor({ state: "detached" });
      says("a volume set while the page loads takes");

      await app.visit(at("First"), "First");
      await plays("a page left as it is", 1);
      await until("the hold of a page that plays", 5_000, async () => (await holds("First")) === "playing");
      await speaker("First").click();
      await plays("a muted page", 0);
      if ((await holds("First")) !== "none") fail("a muted page holds an update back");
      await page.mouse.move(700, 500);
      await app.visit(at("Second"), "Second");
      await plays("another tab beside the muted one", 1);
      says("a tab's speaker mutes that tab alone, and an update does not wait for it");

      await volume(50);
      await plays("a frame of another site", 0.5);
      if ((await holds("Second")) !== "playing") fail("a quieter page does not hold an update back");
      await main((electron, at) => globalThis.pageAt(at).reload(), "/Second");
      await sleep(1_000);
      await plays("the page reloaded", 0.5);
      const address = page.getByRole("combobox", { name: "Address" });
      await address.fill(at("Third", "localhost"));
      await address.press("Enter");
      await page.getByRole("tab", { name: "Third", selected: true }).waitFor();
      await plays("another site in the same tab", 0.5);
      says("a tab made quieter stays so through a reload and on another site");

      await speaker("Third").hover();
      await card().waitFor();
      const over = await card().boundingBox();
      const below = await page.locator(".web-page.is-front").boundingBox();
      await page.mouse.move(over.x + over.width / 2, over.y + over.height / 2, { steps: 6 });
      await sleep(600);
      if (!(await card().isVisible())) fail("the volume went away under the pointer");
      const slider = await card().getByRole("slider").boundingBox();
      await page.mouse.move(slider.x + slider.width / 2, slider.y + slider.height / 2);
      await page.mouse.down();
      await page.mouse.move(slider.x + slider.width / 4, below.y + 200, { steps: 6 });
      await sleep(600);
      if (!(await card().isVisible())) fail("the volume went away while it was dragged");
      await page.mouse.up();
      await card().waitFor({ state: "hidden", timeout: patient(3_000) });
      await plays("the slider dragged to a quarter", 0.25);
      await speaker("Third").hover();
      await card().waitFor();
      // Straight onto the page, over nothing of Feresa's own, and there it moves on.
      await page.mouse.move(below.x + below.width / 2, below.y + below.height / 2);
      await page.mouse.move(below.x + below.width / 2 + 20, below.y + below.height / 2);
      await card().waitFor({ state: "hidden", timeout: patient(3_000) });
      says("resting on the speaker shows the volume, which goes once the pointer is over the page");

      stage(withInterface("one", `globalThis.interfaceIs = "one";`));
      await until("the interface one", 40_000, () => page.evaluate(() => globalThis.interfaceIs === "one"), 50);
      await until("the update's end", 20_000, () => page.evaluate(() => globalThis.feresaInterface.swaps === undefined), 50);
      await plays("the page after an update around it", 0.25);
      await volume(75);
      await plays("the volume set by the new interface", 0.75);
      stage(withProgram("two"));
      await until("the program two", 40_000, () => main(() => globalThis.programIs === "two").catch(() => false), 100);
      await until("the program's update to end", 20_000, () => page.evaluate(() => globalThis.feresaInterface.swaps === undefined), 50);
      await plays("the page after an update of the window's program", 0.75);
      says("updates of the interface and of the window's program leave the sound alone, and it can still be changed");

      const restart = async () => {
        await main((electron) => electron.session.defaultSession.flushStorageData());
        await sleep(1_000);
        await app.closeWindow();
        // It reaches one run of the program only.
        delete app.spawn;
        main = await reachMain(app);
        await app.start();
        await app.page.getByRole("tab", { name: /Third/, selected: true }).waitFor();
      };
      await speaker("Third").click();
      await plays("the tab muted", 0);
      await restart();
      await speaker("Third").waitFor();
      await sleep(2_000);
      await plays("the muted tab after a restart", 0);
      await speaker("Third").click();
      await plays("its volume, unmuted", 0.75);
      await restart();
      await plays("the quieter tab after a restart", 0.75);
      says("a restart keeps the mute and the volume");

      await app.page.locator(".tab", { hasText: "First" }).getByRole("tab").click();
      await until("the muted page", 10_000, async () => web.ticks() > 0);
      // Chromium takes every page Playwright holds for one in view, and lets none of those sleep.
      await app.browser.close();
      const inFace = (script) => main((electron, script) => electron.BrowserWindow.getAllWindows()[0].webContents.executeJavaScript(`void (${script})`), script);
      const pick = (name, what) => inFace(`[...document.querySelectorAll(".tab")].find((one) => one.textContent.includes("${name}")).querySelector("${what}").click()`);
      const later = () =>
        main(() => {
          const now = Date.now;
          Date.now = () => now() + 11 * 60_000;
        });
      const ticksIn = async (ms) => {
        const before = web.ticks();
        await sleep(ms);
        return web.ticks() - before;
      };
      await later();
      await sleep(6_000);
      await plays("a quieter page out of view, which stays awake", 0.75);
      await pick("Third", ".tab-label");
      await sleep(3_000);
      if ((await ticksIn(1_000)) === 0) fail("the muted page did nothing before it slept, so this proves nothing");
      await later();
      await until("the sleep of the muted page", 15_000, async () => (await ticksIn(1_000)) === 0);
      await pick("First", ".tab-speaker");
      await pick("Third", ".tab-speaker");
      await plays("a page that slept, unmuted from its tab", 1);
      says("a muted page sleeps out of view and a quieter one does not, and unmuting wakes it where it was");
    });
  } finally {
    forget(["one", "two"]);
    web.close();
  }
}
