// The interface's own process ends by itself: the interface comes back in the same window, with its tabs and what was
// typed. One that ends again right away stays away and says so.

import { readFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { chromium, DESKTOP, freePort, patient, running, sleep, until } from "../../e2e-lib.mjs";
import { fail, withApp } from "../app.mjs";
import { inPage, press, reachMain } from "../main-process.mjs";
import { forget, installFor, withInterface, writeProgram } from "../staging.mjs";

const HOME = `<!doctype html><title>Home</title><body>
<button id=open style="position:fixed;bottom:0;left:0" onclick="popup = window.open('/sign-in','sign','width=400,height=300')">Open</button>`;
const SIGN_IN = `<!doctype html><title>Sign in</title><input id=password type=password>`;

async function site() {
  const port = await freePort();
  const server = createServer(({ url }, answer) => answer.writeHead(200, { "content-type": "text/html" }).end(url === "/sign-in" ? SIGN_IN : HOME));
  await new Promise((done) => server.listen(port, "127.0.0.1", done));
  return { address: `http://127.0.0.1:${port}/`, close: () => (server.closeAllConnections(), server.close()) };
}

/** Ends the process that draws the interface. `next` then gives the page that is in the window, over a new line: Playwright gives up on one that crashed. */
async function crash(app, main) {
  const end = () => main((electron) => {
    const pid = electron.BrowserWindow.getAllWindows()[0].webContents.getOSProcessId();
    process.kill(pid);
    return pid;
  });
  const pid = await end();
  await until("the interface's process to end", 5_000, async () => !running(pid), 20);
  return async (selector) => {
    await app.browser.close().catch(() => {});
    await until("another process for the interface", 15_000, () => main((electron, pid) => {
      const now = electron.BrowserWindow.getAllWindows()[0].webContents.getOSProcessId();
      return now !== 0 && now !== pid;
    }, pid), 50);
    const { port } = app;
    app.browser = await until("the debugging port", 15_000, () => chromium.connectOverCDP(`http://127.0.0.1:${port}`), 50);
    app.page = await until("the window's page", 15_000, async () => app.browser.contexts().flatMap((context) => context.pages()).find((page) => page.url().startsWith("feresa://app")));
    app.page.setDefaultTimeout(patient(10_000));
    await app.page.locator(selector).first().waitFor({ timeout: patient(20_000) });
    return app.page;
  };
}

async function comesBack(says) {
  const web = await site();
  try {
    await withApp(async (app) => {
      const main = await reachMain(app);
      await app.start();
      await app.addProject();
      const { pid } = app.window;
      await app.newSession();
      await app.say("say hello");
      await app.page.locator(".chat-row").filter({ hasText: "hello" }).last().waitFor({ timeout: patient(20_000) });
      await app.page.getByRole("button", { name: "Stop", exact: true }).waitFor({ state: "hidden" });
      await app.page.getByRole("textbox", { name: "Message" }).fill("not sent yet");
      await app.visit(web.address, "Home");
      await press(main, web.address, "#open");
      await app.page.getByRole("tab", { name: "Sign in", selected: true }).waitFor();
      const views = () => main((electron) => electron.BrowserWindow.getAllWindows()[0].contentView.children.length);
      const before = await views();
      await app.page.getByRole("tab", { name: "Home" }).click();
      // A draft is stored a moment after the last key.
      await sleep(1_500);

      let page = await (await crash(app, main))(".sidebar-top");
      if (app.window.exitCode !== null || !running(pid)) fail("the window was replaced");
      const left = await until("the pop-up's view to go", 10_000, async () => (await views()) < before && true).catch(() => fail(`the window has ${before} views, as before`));
      if (!left) fail("the pop-up lies over the window");
      await page.getByRole("tab", { name: "Home" }).waitFor();
      await page.getByRole("tab", { name: "Sign in" }).waitFor();
      await page.getByRole("tab", { name: "Home" }).click();
      await until("the page", 20_000, async () => (await inPage(main, web.address, "document.title")) === "Home");
      await page.getByRole("tab").first().click();
      const message = page.getByRole("textbox", { name: "Message" });
      await until("the text that was not sent", 10_000, async () => (await message.inputValue()) === "not sent yet");
      await app.say("say still here");
      await page.locator(".chat-row").filter({ hasText: "still here" }).last().waitFor({ timeout: patient(20_000) });
      says("the interface comes back in the same window, with its tabs and the text that was not sent, and the chat goes on");

      page = await (await crash(app, main))("text=Open it again");
      await sleep(2_000);
      if ((await page.locator(".sidebar-top").count()) !== 0) fail("the interface came back all the same");
      await page.getByRole("link", { name: "Open it again" }).click();
      await page.locator(".sidebar-top").waitFor({ timeout: patient(20_000) });
      await page.getByRole("tab", { name: "Home" }).waitFor();
      says("when it ends again right away the window says so, and a click brings the interface back");
    });
  } finally {
    web.close();
  }
}

/** An update inside the window whose interface ends before it shows, with another program or without. */
const goesBack = (name, hasProgram) => async (says) => {
  const web = await site();
  try {
    await withApp(async (app) => {
      const { install, stage } = installFor(app);
      const main = await reachMain(app);
      await app.start();
      await app.addProject();
      await app.newSession();
      await app.say("say hello");
      await app.page.getByRole("button", { name: "Stop", exact: true }).waitFor({ state: "hidden" });
      await app.visit(web.address, "Home");
      const views = () => main((electron) => electron.BrowserWindow.getAllWindows()[0].contentView.children.length);
      const before = await views();
      await press(main, web.address, "#open");
      await app.page.getByRole("tab", { name: "Sign in", selected: true }).waitFor();
      if ((await views()) !== before + 1) fail("the pop-up has no view of its own, so this proves nothing");
      // Its own process ends while the update still waits for it to show.
      const build = withInterface(name, `globalThis.interfaceIs = "ends"; globalThis.feresaCarried = new Proxy({}, { get: () => { for (;;); } });`);
      if (hasProgram) writeProgram(join(build.folder, "resources", "app", "code"), name);
      stage(build);
      await until("the update to begin", 40_000, () => main((electron) => electron.BrowserWindow.getAllWindows()[0].webContents.executeJavaScript("feresaInterface.swaps === true")), 20).catch(() => {});
      await sleep(1_500);
      const page = await (await crash(app, main))(".sidebar-top");
      await page.getByText("Feresa went back to the version before", { exact: false }).waitFor({ timeout: patient(40_000) });
      if ((await page.evaluate(() => globalThis.interfaceIs)) !== undefined) fail("the interface that failed is there again");
      if (await page.evaluate(() => feresaShell.invoke("update_brought"))) fail("the interface from before counts as the update's");
      if (hasProgram && (await main(() => globalThis.programIs)) !== name) fail("the update's program never ran, so this proves nothing");
      if (readFileSync(join(install, DESKTOP), "utf8") !== "before") fail("the program from before is not back in place");
      if ((await views()) !== before) fail("the pop-up's view was left in the window");
      await page.getByRole("tab", { name: "Home" }).click();
      await until("the page", 20_000, async () => (await inPage(main, web.address, "document.title")) === "Home");
      says("an update whose interface ends as it starts gives its place back to the one before, and leaves no pop-up in the window");
    });
  } finally {
    web.close();
    forget([name]);
  }
};

export const parts = { comesBack, goesBack: goesBack("ends", false), goesBackWithProgram: goesBack("ends-too", true) };
