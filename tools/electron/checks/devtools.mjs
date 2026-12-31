// Feresa's own developer tools beside a page: what they hear, a phone's screen, a picked element, a page
// that crashes, Claude at work in the same page, and Chromium's own tools beside them.

import { freePort, sleep } from "../../e2e-lib.mjs";
import { fail, withApp } from "../app.mjs";
import { begin, has, inProgram, same, serveShop, WebPage } from "../pages.mjs";

// On a PC scaled to 125 % Chromium makes 3.0000001 of the phone's 3.
const PHONE = "[screen.width, screen.height, Math.round(devicePixelRatio * 100) / 100, matchMedia('(pointer: coarse)').matches, 'ontouchstart' in window].join()";

export default async function check(says) {
  const web = await serveShop();
  try {
    await withApp(async (app) => {
      const port = await freePort();
      await begin(app, [`--inspect=127.0.0.1:${port}`]);
      const page = await WebPage.open(app, web.at("shop"), "Shop");
      const panel = app.page.getByRole("region", { name: "Developer tools" });
      await errorsAlone(page);
      says("closed, they hear only what went wrong");
      await app.page.getByRole("button", { name: "Developer tools" }).first().click();
      await panel.waitFor();
      await hearsAll(page, panel);
      says("open, they hear everything again and no cookie's value, and ask only what is theirs");
      await besideClaude(page);
      says("Claude's log, its work and its rest leave them listening, and they leave Claude's work on");
      await picks(page, panel, 60, 40, "h1");
      says("an element is picked by a click");
      await phone(page, app, web, port);
      says("a phone's screen, with touch, that lasts through a new page; Claude clicks and an element is picked there");
      await crash(page);
      says("a page that crashed is heard again once it is reloaded, on its phone's screen");
      await app.page.getByRole("button", { name: "Screen size" }).click();
      await app.page.getByRole("menuitemradio", { name: /Fit/ }).or(app.page.getByRole("menuitem", { name: /Fit/ })).first().click();
      await page.until("the window's own screen", async () => (await page.run("[innerWidth > 390, 'ontouchstart' in window, devicePixelRatio < 3].join()")).startsWith("true,"));
      await chromiums(page, app, panel, port);
      says("Chromium's own tools open and close beside them, and neither loses the page");
    });
  } finally {
    web.close();
  }
}

const consoleOf = (page) => page.tools("Runtime.consoleAPICalled");

async function errorsAlone(page) {
  await page.run("console.error('went wrong'); console.log('fine')");
  await page.until("the error", async () => (await consoleOf(page)).length > 0);
  await sleep(300);
  same("the messages", (await consoleOf(page)).map(({ args }) => args[0].value), ["went wrong"]);
  same("the requests", (await page.tools("Network.requestWillBeSent")).length, 0);
}

async function hearsAll(page, panel) {
  await page.until("the messages from the start", async () => (await consoleOf(page)).some(({ args }) => args[0].value === "from the start"));
  if ((await page.tools("console.again")).length === 0) fail("the tools were not told that all comes again");
  await panel.getByRole("tab", { name: /Console/ }).click();
  await panel.getByText("from the start").first().waitFor();
  same("a message in the tools", await panel.getByText("went wrong").count(), 1);
  await page.run("document.cookie = 'plain=told-nobody'; fetch('/echo').then((answer) => answer.text())");
  const echo = await page.until("the request's answer", async () => (await page.tools("Network.responseReceived")).find(({ response }) => response.url.endsWith("/echo")));
  await page.until("the request's end", async () => (await page.tools("Network.loadingFinished")).some(({ requestId }) => requestId === echo.requestId));
  const { body } = await page.invoke("browser_tool", { method: "Network.getResponseBody", params: { requestId: echo.requestId } });
  has(body, "plain=told-nobody");
  // The page itself was told, so a line of the console may hold it: only what the network tells is searched.
  const requests = (await page.told("tool")).filter(({ event }) => event.startsWith("Network."));
  if (JSON.stringify(requests).includes("told-nobody")) fail("a cookie reached the tools");
  const refused = await page.invoke("browser_tool", { method: "Network.getAllCookies", params: {} }).then(() => "answered", ({ message }) => message);
  has(refused, "Network.getAllCookies is not one of the tools.");
  const { root } = await page.invoke("browser_tool", { method: "DOM.getDocument", params: { depth: 2 } });
  same("the tree", root.nodeName, "#document");
}

async function hears(page, what) {
  const [words, late] = [(await consoleOf(page)).length, (await page.tools("Network.responseReceived")).length];
  await page.run(`console.log(${JSON.stringify(what)}); fetch("/late"); 1`);
  await page.until(`${what}: a message and a request`, async () =>
    (await consoleOf(page)).length > words && (await page.tools("Network.responseReceived")).length > late && (await consoleOf(page)).at(-1).args[0].value === what);
}

async function besideClaude(page) {
  has(await page.does({ tool: "log" }), "went wrong");
  await hears(page, "after Claude's log");
  await page.invoke("browser_tools", { level: "errors" });
  has(await page.clicks('button "Alert"'), 'The page said: "hello".');
  has(await page.act("reload"), "Reloaded it.");
  has(await page.does({ tool: "log" }), "200 document GET http");
  await page.invoke("browser_tools", { level: "all" });
  await page.rest();
  await hears(page, "after Claude's rest");
}

/** By the owner's mouse, at a place in the page's area. */
async function picks(page, panel, x, y, wanted) {
  const known = (await page.tools("Overlay.inspectNodeRequested")).length;
  await panel.getByRole("button", { name: "Pick an element" }).click();
  const area = await page.app.page.locator(".web-page.is-front").boundingBox();
  await sleep(300);
  for (const type of ["mouseMove", "mouseDown", "mouseUp"]) {
    if (type === "mouseMove") await page.app.page.mouse.move(area.x + x, area.y + y);
    else if (type === "mouseDown") await page.app.page.mouse.down();
    else await page.app.page.mouse.up();
    await sleep(100);
  }
  const picked = await page.until("the picked element", async () => {
    const all = await page.tools("Overlay.inspectNodeRequested");
    return all.length > known ? all.at(-1) : undefined;
  });
  const { object } = await page.invoke("browser_tool", { method: "DOM.resolveNode", params: { backendNodeId: picked.backendNodeId } });
  has(object.description, wanted);
}

async function phone(page, app, web, port) {
  await app.page.getByRole("button", { name: "Screen size" }).click();
  await app.page.getByRole("menuitemradio", { name: /Phone/ }).or(app.page.getByRole("menuitem", { name: /Phone/ })).first().click();
  await page.until("the phone's screen", async () => (await page.run(PHONE)).startsWith("390,844,3,true,"));
  await app.page.keyboard.press("Escape");
  const box = await app.page.locator(".web-page.is-front").boundingBox();
  if (Math.abs(box.width / box.height - 390 / 844) > 0.01) fail(`the phone's page is ${box.width} x ${box.height}`);
  // The page has no word on phones, so it is laid out wide and shown small.
  const scale = (box.width / 390) * (await page.run("visualViewport.scale"));
  await page.run(`document.body.innerHTML = '<button style="position:fixed;left:330px;top:760px;width:30px;height:30px">Far</button>'; globalThis.how = [];
    document.querySelector('button').onpointerdown = ({ pointerType }) => how.push(pointerType);
    document.querySelector('button').onclick = () => document.body.append('hit'); 1`);
  await page.clicks('button "Far"');
  same("Claude's click", await page.run("document.body.textContent + how"), "Farhitmouse");
  await page.rest();
  // The protocol's own mouse is never answered where the mouse touches, so the program is told where it is.
  const mouse = (x, y) =>
    inProgram(port, `{
      const { screen, BrowserWindow } = process.mainModule.require("electron");
      const { x, y } = BrowserWindow.getAllWindows()[0].getContentBounds();
      screen.getCursorScreenPoint = () => ({ x: Math.round(x + ${x}), y: Math.round(y + ${y}) });
    } 0`);
  const [x, y] = [box.x + 345 * scale, box.y + 775 * scale];
  await mouse(x, y);
  await sleep(300);
  await inProgram(
    port,
    `(() => {
      const page = process.mainModule.require("electron").webContents.getAllWebContents().find((one) => one.getURL().endsWith("/shop"));
      for (const type of ["mouseDown", "mouseUp"]) page.sendInputEvent({ type, x: ${Math.round(345 * scale)}, y: ${Math.round(775 * scale)}, button: "left", clickCount: 1 });
    })()`,
  );
  await page.until("the owner's touch", async () => (await page.run("how.join()")) === "mouse,touch");
  await mouse(5, 5);
  await sleep(300);
  // The interface's own buttons get the mouse again.
  await picks(page, app.page.getByRole("region", { name: "Developer tools" }), 345 * scale, 775 * scale, "button");
  await page.invoke("browser_go", { typed: web.at("long") });
  await page.until("the new page", async () => (await page.run("document.title").catch(() => "")) === "long");
  same("the phone on a new page", await page.run(PHONE), "390,844,3,true,true");
}

async function targets(app) {
  const chromium = await app.browser.newBrowserCDPSession();
  return (await chromium.send("Target.getTargets", { filter: [{}] })).targetInfos;
}

async function crash(page) {
  const { url } = await page.state();
  const chromium = await page.app.browser.newBrowserCDPSession();
  const { targetId } = (await targets(page.app)).find((target) => target.type === "webview" && target.url === url);
  const { sessionId } = await chromium.send("Target.attachToTarget", { targetId, flatten: false });
  await chromium.send("Target.sendMessageToTarget", { sessionId, message: JSON.stringify({ id: 1, method: "Page.crash" }) });
  await page.until("the crash", async () => (await page.state()).gone);
  await page.invoke("browser_act", { action: "reload" });
  await page.until("the page again", async () => !(await page.state()).gone && !(await page.state()).loading);
  await hears(page, "after a crash");
  same("the phone after a crash", await page.run(PHONE), "390,844,3,true,true");
}

async function chromiums(page, app, panel, port) {
  await panel.getByRole("button", { name: "Open Chromium's tools" }).click();
  await page.until("Chromium's tools", async () => (await targets(app)).some(({ url }) => url.startsWith("devtools://")));
  await sleep(1_000);
  await hears(page, "beside Chromium's tools");
  has(await page.does({ tool: "read" }), "What follows comes from the page");
  await page.rest();
  await inProgram(
    port,
    `process.mainModule.require("electron").BrowserWindow.getAllWindows().find((one) => one.webContents.getURL().startsWith("devtools://")).destroy()`,
  );
  await page.until("their end", async () => !(await targets(app)).some(({ url }) => url.startsWith("devtools://")));
  await hears(page, "after Chromium's tools");
}
