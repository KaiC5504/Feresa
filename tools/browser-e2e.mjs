// End-to-end check of the browser tabs on Feresa Dev, in scratch folders, with the fake claude and
// a web server of its own.
//
//   node tools/browser-e2e.mjs [--no-build]
//
// Builds the debug app into target\next (tools/update.ps1 -Dev) and the fake claude beside it, then
// opens pages as the owner would and looks at them in pictures of the window. The steps are the
// functions in `steps`, in their order, and each says one line. The window lies off every screen,
// never comes to the front, and makes no sound. It only ever stops processes it started, by pid.

import { spawn } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { constants, setPriority, tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import {
  attach,
  BUILT,
  buildDev,
  buildFakeClaude,
  cleanUp,
  Core,
  coreFile,
  DESKTOP,
  FAKE,
  feresaDevRuns,
  installDev,
  launch,
  processesNaming,
  refuseBesideFeresaDev,
  running,
  runsFromInstall,
  scratchLayout,
  sleep,
  stage,
  until,
} from "./e2e-lib.mjs";

const SITE = [10, 200, 30];
const FILE = [200, 20, 120];
const CHANGED = [20, 90, 210];
const DOWNLOAD = "numbers.csv";
const DOWNLOADED = Buffer.from(Array.from({ length: 300_000 }, (_, i) => `${i},${i * i}\n`).join(""));
/**
 * The debugging ports, each written into the browser's own folder, reach the interface and the pages apart.
 * The colours are compared exactly, and a screen's own colour profile would shift them.
 */
const BROWSER_ARGS = "--remote-debugging-port=0 --mute-audio --force-color-profile=srgb";
/** Longer than an update waits once the window is left alone. */
const HELD_MS = 8_000;

setPriority(constants.priority.PRIORITY_BELOW_NORMAL);

const layout = scratchLayout("feresa-browser-e2e-");
const pagesFolder = join(layout.dataDir, "browser");
const project = join(layout.scratch, "project");

const fail = (why) => {
  throw new Error(why);
};
const same = (what, found, wanted) => {
  const [is, should] = [JSON.stringify(found), JSON.stringify(wanted)];
  if (is !== should) fail(`${what}: ${is}, not ${should}`);
};

/** The web server: every page is one flat colour, so a picture of the window tells it from Feresa. */
function serve() {
  const far = "Expires=Fri, 31 Dec 2032 00:00:00 GMT";
  const flat = (title, body = "", style = "") =>
    `<!doctype html><title>${title}</title><body style="margin:0;background:rgb(${SITE});${style}">${body}`;
  const server = createServer((request, response) => {
    const { port } = server.address();
    if (request.url === `/${DOWNLOAD}`) {
      response.writeHead(200, { "Content-Type": "text/csv", "Content-Disposition": "attachment", "Content-Length": DOWNLOADED.length });
      response.end(DOWNLOADED);
      return;
    }
    const pages = {
      "/": [flat("Site", "needle <b>and</b> another needle")],
      "/tall": [flat("Tall", "", "height:4000px")],
      "/form": [flat("Form", "<input id=field>")],
      "/opener": [flat("Opener")],
      "/popup": [flat("Popup")],
      "/claude": [
        flat(
          "Claude",
          `<button id=add onclick="add.textContent = 'Pressed ' + ++n">Press</button><p id=out></p>
          <script>let n = 0; setInterval(() => (out.textContent = performance.now()), 30)</script>`,
        ),
      ],
      "/tools": [flat("Tools", `<meta name=viewport content="width=device-width"><h1 class=title style="margin:0;font-size:60px">Orders</h1>`)],
      "/files": [flat("Files", `<a id=link href="/${DOWNLOAD}">numbers</a>`)],
      "/sign-in": [
        flat("Signed in", `<iframe src="http://localhost:${port}/framed"></iframe>`),
        "a-session=1; Path=/",
        `b-lasting=2; Path=/; ${far}`,
        "c-hidden=3; HttpOnly; SameSite=Strict",
        "d-domain=4; Domain=feresa-test.localhost; SameSite=Lax",
        `e-deep=5; Path=/deep/er; Domain=feresa-test.localhost; ${far}`,
      ],
      "/framed": ["framed", "f-partitioned=6; Secure; SameSite=None; Partitioned"],
      "/secure": [flat("Secure"), "g-secure=7; Secure; SameSite=Lax", `h-secure-lasting=8; Secure; ${far}`],
      "/echo": [`<title>Echo</title>${request.headers.cookie ?? "none"}`],
    };
    const [body, ...cookies] = pages[request.url] ?? [""];
    response.writeHead(pages[request.url] ? 200 : 404, { "Content-Type": "text/html", "Set-Cookie": cookies });
    response.end(body);
  });
  return new Promise((done) => server.listen(0, "127.0.0.1", () => done(server)));
}

/** What tools/e2e-window.ps1 sees of the real window, one question at a time. */
class Eye {
  constructor() {
    this.shell = spawn("pwsh", ["-NoProfile", "-File", join(import.meta.dirname, "e2e-window.ps1")], {
      stdio: ["pipe", "pipe", "inherit"],
    });
    this.waiting = [];
    createInterface({ input: this.shell.stdout }).on("line", (line) => this.waiting.shift()?.(JSON.parse(line)));
  }

  async ask(question) {
    const { answer, error } = await new Promise((done) => {
      this.waiting.push(done);
      this.shell.stdin.write(`${JSON.stringify(question)}\n`);
    });
    if (error !== undefined) throw new Error(error);
    return answer;
  }

  close() {
    this.shell.stdin.end();
  }
}

/** The port a browser whose data is in `folder` listens on. */
async function portOf(folder) {
  const port = Number(readFileSync(join(folder, "EBWebView", "DevToolsActivePort"), "utf8").split("\n")[0]);
  const answer = await fetch(`http://127.0.0.1:${port}/json/version`);
  return answer.ok ? port : undefined;
}

/** The pages the shell has made, without the empty one it keeps for itself. */
async function madePages() {
  if (!existsSync(pagesFolder)) return [];
  const port = await portOf(pagesFolder).catch(() => undefined);
  if (port === undefined) return [];
  const all = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  return all.filter(({ type, url }) => type === "page" && url !== "about:blank");
}

/** Asks one page over the DevTools protocol, which the interface has no part in. */
async function askPage(address, method, params = {}) {
  const page = await until(`the page ${address}`, 15_000, async () => (await madePages()).find(({ url }) => url === address));
  const socket = new WebSocket(page.webSocketDebuggerUrl);
  try {
    const answered = new Promise((done, failed) => {
      socket.addEventListener("message", ({ data }) => {
        const { id, result, error } = JSON.parse(data);
        if (id === 1) error === undefined ? done(result) : failed(new Error(error.message));
      });
      socket.addEventListener("error", () => failed(new Error(`${address} does not take questions`)));
    });
    socket.addEventListener("open", () => socket.send(JSON.stringify({ id: 1, method, params })));
    return await answered;
  } finally {
    socket.close();
  }
}

/** Runs a script in a page, as the answer to a click in it when `clicked`. */
async function run(address, expression, clicked = false) {
  const ask = { expression, returnByValue: true, awaitPromise: true, userGesture: clicked };
  const { result, exceptionDetails } = await askPage(address, "Runtime.evaluate", ask);
  if (exceptionDetails !== undefined) fail(`${expression}: ${exceptionDetails.exception?.description}`);
  return result.value;
}

/** Every cookie the browser has, without the few fields it makes up itself. */
async function cookies(address) {
  const { cookies } = await askPage(address, "Network.getAllCookies");
  return cookies
    .map(({ name, value, domain, path, expires, httpOnly, secure, sameSite, session, partitionKey }) =>
      JSON.stringify({ name, value, domain, path, expires: session ? undefined : expires, httpOnly, secure, sameSite, session, partitionKey }),
    )
    .sort();
}

/** One window of Feresa Dev: its interface, and its pixels. */
class Feresa {
  constructor(eye) {
    this.eye = eye;
  }

  async start() {
    for (const folder of [pagesFolder, join(layout.dataDir, "webview")])
      rmSync(join(folder, "EBWebView", "DevToolsActivePort"), { force: true });
    const { pid } = launch(layout, 0, { FERESA_CLAUDE_EXE: FAKE, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: BROWSER_ARGS });
    await this.reach(pid);
  }

  /** `ready` is something its interface shows once it is up. */
  async reach(pid, ready = null) {
    this.pid = pid;
    layout.started.add(pid);
    const port = await until("the interface's debugging port", 60_000, () => portOf(join(layout.dataDir, "webview")));
    ({ browser: this.browser, page: this.page } = await attach(port, ready));
    this.window = await until("the window", 20_000, async () => (await this.eye.ask({ do: "main", pid, title: "Feresa Dev" })) || undefined);
    this.scale = await this.page.evaluate(() => devicePixelRatio);
    layout.started.add(await until("the core", 30_000, async () => coreFile(layout).pid));
  }

  async leave() {
    await this.browser.close().catch(() => {});
    await until("the window to go", 30_000, async () => !running(this.pid));
  }

  emit(event, payload = null) {
    return this.page.evaluate((ask) => window.__TAURI_INTERNALS__.invoke("plugin:event|emit", ask), { event, payload });
  }

  /** The names of the tabs, the one in front marked. */
  tabs() {
    return this.page
      .getByRole("tab")
      .evaluateAll((all) => all.map((tab) => (tab.ariaSelected === "true" ? "> " : "") + tab.innerText.trim()));
  }

  async inFront(name) {
    await this.page.getByRole("tab", { name, exact: true, selected: true }).waitFor({ timeout: 15_000 });
  }

  async turnTo(name) {
    await this.page.getByRole("tab", { name, exact: true }).click();
    await this.inFront(name);
  }

  /** Types an address in a page tab of its own. */
  async visit(address, title) {
    await this.page.getByRole("button", { name: "New tab", exact: true }).click();
    await this.page.getByRole("menuitem", { name: "Browser page" }).click();
    await this.type(address, title);
  }

  async type(address, title) {
    const box = this.page.getByRole("combobox", { name: "Address" });
    await box.fill(address);
    await box.press("Enter");
    await this.inFront(title);
  }

  async menu(name) {
    await this.page.getByRole("button", { name: "Browser menu" }).click();
    const menu = this.page.getByRole("menu", { name: "Browser menu" });
    await menu.waitFor();
    if (name !== undefined) await menu.getByRole("menuitem", { name }).click();
    return menu;
  }

  /** The download stands in the list, finished. */
  async isListed() {
    await this.menu("Downloads");
    const row = this.page.locator(".page-pop").getByRole("group", { name: DOWNLOAD });
    await row.getByRole("button", { name: "Open" }).waitFor({ timeout: 15_000 });
    await this.page.keyboard.press("Escape");
    await this.page.locator(".page-pop").waitFor({ state: "detached", timeout: 5_000 });
  }

  box(selector) {
    return this.page.locator(selector).first().boundingBox();
  }

  /** The page's own window, as Windows has it. */
  async view() {
    const views = await this.eye.ask({ do: "views", window: this.window });
    const pages = views.filter(([, visible, , y]) => visible === 1 && y > 0);
    if (pages.length > 1) fail(`${pages.length} pages show at once`);
    if (pages.length === 0) return undefined;
    const [handle, , x, y, width, height] = pages[0];
    return { handle, at: [x, y, x + width, y + height] };
  }

  /** The page lies exactly where the interface has left room for it. */
  async isInPlace(room = ".page-area") {
    await until("the page in its place", 5_000, async () => {
      const { x, y, width, height } = await this.box(room);
      const wanted = [x, y, x + width, y + height].map((edge) => Math.round(edge * this.scale));
      return JSON.stringify((await this.view())?.at) === JSON.stringify(wanted);
    }).catch(async (error) => fail(`${error.message}: it is at ${(await this.view())?.at}, the room at ${JSON.stringify(await this.box(room))} times ${this.scale}`));
  }

  /** Waits until the window shows each colour at its point, in the interface's own measure. */
  async shows(what, wanted) {
    const points = wanted.map(([x, y]) => [Math.floor(x * this.scale), Math.floor(y * this.scale)]);
    let seen;
    await until(what, 5_000, async () => {
      seen = await this.eye.ask({ do: "colours", window: this.window, points });
      return seen !== null && wanted.every(([, , is], i) => (typeof is === "function" ? is(seen[i]) : is.join() === seen[i].join()));
    }).catch(() => fail(`${what}: the window shows ${JSON.stringify(seen)}`));
  }

  /** The colours a point goes through while `change` happens. */
  async watch([x, y], ms, change) {
    const at = { x: Math.floor(x * this.scale), y: Math.floor(y * this.scale) };
    const watching = this.eye.ask({ do: "watch", window: this.window, ...at, ms });
    await sleep(100);
    const [seen] = await Promise.all([watching, change()]);
    return seen;
  }

  async colourOf(selector) {
    const text = await this.page.locator(selector).first().evaluate((element) => getComputedStyle(element).backgroundColor);
    return text.match(/\d+/g).slice(0, 3).map(Number);
  }
}

const isSite = ([r, g, b]) => [r, g, b].join() === SITE.join();
/** The page itself, or its picture under the dimming of a dialog. */
const isGreen = ([r, g, b]) => g > 3 * r && g > 3 * b;
const isDark = (colour) => Math.max(...colour.slice(0, 3)) < 80;

let app;
let web;
let known;

async function nothingBeforeAPage() {
  await app.page.getByRole("button", { name: /^New session in / }).first().click();
  const links = `[the site](${web}/) and [the tall one](HTTP://127.0.0.1:${new URL(web).port}/tall) and [the report](the%20report%20%231.html) and \`pages/plain.html\` and \`pages/missing.html\``;
  await app.page.getByRole("textbox", { name: "Message" }).fill(`say See ${links}`);
  await app.page.getByRole("button", { name: "Send" }).click();
  await app.page.locator(".assistant a", { hasText: "plain.html" }).waitFor({ timeout: 60_000 });
  app.chat = (await app.tabs())[0].slice(2);
  if (existsSync(pagesFolder)) fail("the browser folder is there before the first page");
  same("the browser's processes before the first page", processesNaming(pagesFolder).length, 0);
  if (!feresaDevRuns()) fail("the guard would let another run start beside this window");
  return "no browser folder and no process of its own before the first page";
}

async function linksInAChat() {
  const links = app.page.locator(".assistant a");
  same("the links in the chat", await links.allInnerTexts(), ["the site", "the tall one", "the report", "pages/plain.html"]);
  const from = performance.now();
  await links.filter({ hasText: "the site" }).click();
  await app.inFront("Site");
  const area = await app.box(".page-area");
  await app.shows("the first page", [[area.x + area.width / 2, area.y + area.height / 2, SITE]]);
  const took = Math.round(performance.now() - from);
  for (const [link, title, colour] of [["the tall one", "Tall", SITE], ["the report", "Report", FILE], ["plain.html", "Plain", FILE]]) {
    await app.turnTo(app.chat);
    await links.filter({ hasText: link }).click();
    await app.inFront(title);
    await app.shows(`${title} with its colour`, [[area.x + area.width / 2, area.y + area.height / 2, colour]]);
  }
  same("the tabs", await app.tabs(), [app.chat, "> Plain", "Report", "Tall", "Site"]);
  return `two sites and two local HTML files with their CSS open from a chat; the first page after ${took} ms`;
}

/** The slowest of these keys in the message box, from the key to the next frame on the screen, in ms. */
async function typing(text) {
  const box = app.page.getByRole("textbox", { name: "Message" });
  await box.click();
  await app.page.evaluate(() => {
    window.typed = [];
    addEventListener("keydown", (event) => {
      const from = event.timeStamp;
      requestAnimationFrame(() => setTimeout(() => window.typed.push(performance.now() - from)));
    });
  });
  await app.page.keyboard.type(text, { delay: 40 });
  same("what was typed", await box.inputValue(), text);
  await box.fill("");
  const took = (await app.page.evaluate(() => window.typed)).sort((a, b) => a - b);
  return took[Math.floor(took.length * 0.95)];
}

async function claudeWorks() {
  await app.turnTo(app.chat);
  // A tab at work says so in its name, which an exact name would miss.
  const stands = (name) => until(`${name} in front`, 15_000, async () => (await app.tabs()).includes(`> ${name}`));
  const address = `${web}/claude`;
  const asks = [
    `use browser_open ${JSON.stringify({ url: address })}`,
    'use browser_act {"action":"click","at":"e1"}',
    "use browser_screenshot {}",
    "count to 900 slowly",
  ];
  const box = app.page.getByRole("textbox", { name: "Message" });
  await box.fill(asks.join("\n"));
  await app.page.getByRole("button", { name: "Send" }).click();
  const preview = app.page.getByRole("region", { name: "Claude's page" });
  await preview.waitFor({ timeout: 30_000 });
  await until("Claude's click", 20_000, () => run(address, "add.textContent === 'Pressed 1'"));
  await stands(app.chat);
  same("the page's own window while it is only in the preview", (await app.eye.ask({ do: "views", window: app.window })).length > 0, true);

  const pictures = preview.locator("img");
  await pictures.waitFor({ timeout: 10_000 });
  const seen = await pictures.evaluate(async (image) => {
    const paint = document.createElement("canvas").getContext("2d", { willReadFrequently: true });
    let count = 0;
    const observer = new MutationObserver(() => count++);
    observer.observe(image, { attributes: true, attributeFilter: ["src"] });
    await new Promise((done) => setTimeout(done, 3_000));
    observer.disconnect();
    await image.decode();
    paint.drawImage(image, 0, 0, paint.canvas.width, paint.canvas.height);
    return { count, colour: [...paint.getImageData(paint.canvas.width - 20, 100, 1, 1).data].slice(0, 3) };
  });
  if (!isGreen(seen.colour)) fail(`the preview shows ${seen.colour}`);
  if (seen.count < 5 || seen.count > 18) fail(`${seen.count} pictures came in 3 seconds`);
  const slowest = await typing("typing goes on as fast as ever while the page is live");
  if (slowest >= 45) fail(`a key took ${slowest} ms with the preview moving`);

  await preview.getByRole("button", { name: "Open the page" }).click();
  await stands("Claude");
  await app.isInPlace();
  const card = app.page.getByRole("group", { name: "Claude on this page" });
  await sleep(700);
  await card.getByRole("button", { name: "Take over" }).click();
  await card.getByRole("button", { name: "Give back" }).waitFor({ timeout: 5_000 });
  await sleep(700);
  await card.getByRole("button", { name: "Give back" }).click();
  await card.getByRole("button", { name: "Take over" }).waitFor({ timeout: 5_000 });
  await card.getByRole("button", { name: "Stop" }).click();
  await card.waitFor({ state: "detached", timeout: 15_000 });
  await app.turnTo(app.chat);
  same("the preview once Claude has stopped", await preview.count(), 0);
  same("what Claude did in the chat", await app.page.getByText(/used the browser 3 times/i).count(), 1);
  return `Claude opens, presses and looks at a page behind the chat; its preview gets ${seen.count} pictures in 3 s, 95 % of keys take under ${Math.ceil(slowest)} ms meanwhile; Take over, Give back and Stop work`;
}

async function popUp() {
  await app.visit(`${web}/opener`, "Opener");
  await app.turnTo("Report");
  await app.turnTo("Opener");
  await run(`${web}/opener`, "window.popup = open('/popup', 'x', 'width=300,height=300'); 1", true);
  await app.inFront("Popup");
  const tabs = await app.tabs();
  same("the tab before the pop-up", tabs[tabs.indexOf("> Popup") - 1], "Opener");
  same("what the pop-up reads of its opener", await run(`${web}/popup`, "opener.document.title"), "Opener");
  await run(`${web}/popup`, "setTimeout(() => close(), 50); 1", true);
  await app.inFront("Opener");
  await app.isInPlace();
  if ((await app.tabs()).includes("Popup")) fail("the pop-up closed and its tab stayed");
  return "a pop-up opens beside its opener, keeps the link to it, and gives the front back when it closes itself";
}

async function download() {
  await app.visit(`${web}/files`, "Files");
  await run(`${web}/files`, "link.click(); 1", true);
  await app.isListed();
  const path = join(layout.dataDir, "downloads", DOWNLOAD);
  if (!readFileSync(path).equals(DOWNLOADED)) fail("the downloaded file is not what the server sent");
  const mark = readFileSync(`${path}:Zone.Identifier`, "utf8");
  if (!mark.includes("ZoneId=3")) fail(`the mark of the web reads ${JSON.stringify(mark)}`);
  return "a file downloads whole from a page, with the mark of the web, and stands in the list";
}

async function developerTools() {
  const address = `${web}/tools`;
  await app.visit(address, "Tools");
  await app.page.keyboard.press("F12");
  const tools = app.page.getByRole("region", { name: "Developer tools" });
  await tools.getByRole("treeitem", { name: /class="title"/ }).waitFor({ timeout: 10_000 });
  /** The page goes up to the tools with a square corner, and only their own line is between. */
  const meets = async (what) => {
    await app.isInPlace();
    const { x, y, width, height } = await app.box(".page-area");
    await app.shows(what, [
      [x + width - 1, y + height - 1, SITE],
      [x + width - 1, y + height / 2, SITE],
      [x + width + 3, y + height / 2, isDark],
      [x + 0.5, y + height - 0.5, isDark],
    ]);
    return width;
  };
  const before = await meets("the page beside its tools");
  const edge = await app.box(".tools-handle-left");
  await app.page.mouse.move(edge.x + edge.width / 2, edge.y + 200);
  await app.page.mouse.down();
  await app.page.mouse.move(edge.x + edge.width / 2 + 90, edge.y + 200, { steps: 6 });
  await app.page.mouse.up();
  const wider = (await meets("the page after its tools were made smaller")) - before;
  if (Math.abs(wider - 90) > 1) fail(`the tools were dragged by 90 px, and the page grew by ${wider}`);
  await tools.getByRole("button", { name: "Move to the bottom" }).click();
  await until("the tools under the page", 5_000, async () => (await app.box(".tools")).y > (await app.box(".page-area")).y + 100);
  await app.isInPlace();

  const size = async (name) => {
    await app.page.getByRole("button", { name: "Screen size" }).click();
    await app.page.getByRole("menuitemradio", { name }).click();
  };
  await size("Phone");
  await until("the page at a phone's size", 5_000, () => run(address, "innerWidth === 390 && devicePixelRatio === 3"));
  await app.isInPlace(".page-screen");
  const phone = await app.box(".page-screen");
  await app.shows("the phone's page and what is around it", [
    [phone.x + phone.width / 2, phone.y + phone.height - 4, SITE],
    [phone.x - 8, phone.y + phone.height / 2, isDark],
  ]);
  await size("Fit");
  await until("the page at its own size", 5_000, () => run(address, `innerWidth !== 390 && devicePixelRatio === ${app.scale}`));
  await app.isInPlace();
  await app.page.keyboard.press("F12");
  await tools.waitFor({ state: "detached", timeout: 5_000 });

  const take = async (name) => {
    await app.page.getByRole("button", { name: /^Send to chat/ }).click();
    await app.page.getByRole("menuitem", { name }).click();
  };
  const send = async (title, words) => {
    const card = app.page.getByRole("group", { name: "Send to chat" });
    await card.getByText(title, { exact: true }).waitFor({ timeout: 10_000 });
    await card.getByRole("textbox", { name: "Message to Claude" }).fill(words);
    await app.page.keyboard.press("Enter");
    await card.waitFor({ state: "detached", timeout: 10_000 });
    await app.inFront("Tools");
  };
  await take("Pick an element");
  await app.page.getByRole("group", { name: "Picking an element" }).waitFor({ timeout: 5_000 });
  const heading = await app.view();
  await app.eye.ask({ do: "click", window: heading.handle, x: 40, y: 30 });
  await send("h1.title", "Make this smaller");
  await run(address, 'console.error("The total is missing"); 1');
  await app.page.getByRole("button", { name: "Send to chat, 1 console error" }).waitFor({ timeout: 5_000 });
  await take("Console errors");
  await send("1 console error", "Fix this");
  // Its answer is unread, which its tab says in its name.
  await app.page.getByRole("tab", { name: app.chat }).click();
  for (const words of ["Make this smaller", '<h1 class="title"', "Fix this", "The total is missing"])
    await app.page.getByText(words).first().waitFor({ timeout: 15_000 });

  await app.turnTo("Plain");
  const area = await app.box(".page-area");
  const middle = [area.x + area.width / 2, area.y + area.height / 2];
  await app.shows("the local page before it changes", [[...middle, FILE]]);
  const from = Date.now();
  writeFileSync(join(project, "flat.css"), `body { margin: 0; background: rgb(${CHANGED}) }`);
  await app.shows("the local page after its CSS changed", [[...middle, CHANGED]]);
  return `the tools dock at both sides with no gap, a phone's size shows whole, an element and an error reach the chat, and a local file shows its change after ${Date.now() - from} ms`;
}

async function restart() {
  const name = web.replace("127.0.0.1", "feresa-test.localhost");
  const localhost = web.replace("127.0.0.1", "localhost");
  await app.type(`${name}/sign-in`, "Signed in");
  await run(`${name}/sign-in`, "new Promise((done) => (document.readyState === 'complete' ? done() : addEventListener('load', () => done())))");
  await app.type(`${localhost}/secure`, "Secure");
  // It sets none itself, so what it is sent after the restart was kept.
  const echo = `${localhost}/echo`;
  await app.type(echo, "Echo");
  known = { echo, cookies: await cookies(echo) };
  same("the cookies there are", known.cookies.map((cookie) => JSON.parse(cookie).name[0]).join(""), "abcdefgh");
  await isSignedIn();
  const tabs = await app.tabs();
  await app.emit("feresa://quit");
  await app.leave();
  await app.start();
  await app.inFront("Echo");
  same("the tabs after the restart", await app.tabs(), tabs);
  await isSignedIn();
  same("the pages loaded after the restart", (await madePages()).map(({ url }) => url), [echo]);
  await app.isInPlace();
  await app.isListed();
  return "a restart brings the tabs back in place, loads only the one in front, and keeps the download and all 8 kinds of cookie";
}

async function isSignedIn() {
  const sent = await until("what the server was sent", 15_000, async () => (await run(known.echo, "document.body?.textContent")) || undefined);
  same("what localhost is sent", sent.split("; ").sort(), ["g-secure=7", "h-secure-lasting=8"]);
  same("the cookies", await cookies(known.echo), known.cookies);
}

/** The rest of the steps run while it waits, held by the page in front or by the text in this one. */
async function typeAndStage() {
  known.staged = stage(layout, { desktop: true, core: false, helper: true });
  await app.visit(`${web}/form`, "Form");
  await run(`${web}/form`, "field.focus(); 1", true);
  await askPage(`${web}/form`, "Input.insertText", { text: "half done" });
  await app.turnTo("Tall");
  await until("the tall page", 10_000, () => run(`${web}/tall`, "scrollTo(0, 900); scrollY === 900"));
  return "an update is staged while a field has text in it";
}

async function inTheWindow() {
  await app.turnTo("Site");
  await app.isInPlace();
  const { x, y, width, height } = await app.box(".page-area");
  const whole = [
    [x + width / 2, y + height / 2, SITE],
    [x + 1, y + 1, SITE],
    [x + width - 1, y + 1, SITE],
    [x + width / 2, y + height - 1, SITE],
    [x + 0.5, y + height - 0.5, isDark],
    [x + width - 0.5, y + height - 0.5, isDark],
    [x + width / 2, y - 2, isDark],
  ];
  await app.shows("the page with round bottom corners", whole);
  await app.page.keyboard.press("Control+b");
  await until("the sidebar to fold", 5_000, async () => (await app.box(".page-area")).width > width + 100);
  await app.isInPlace();
  await app.page.keyboard.press("Control+b");
  await until("the sidebar to come back", 5_000, async () => (await app.box(".page-area")).width === width);
  await app.eye.ask({ do: "resize", window: app.window, by: -120 });
  await until("the smaller window", 5_000, async () => (await app.box(".page-area")).width < width);
  await app.isInPlace();
  await app.eye.ask({ do: "resize", window: app.window, by: 120 });
  await until("the larger window", 5_000, async () => (await app.box(".page-area")).width === width);
  await app.shows("the page as before", whole);
  return "the page fills its room to the pixel, with round corners, as the sidebar folds and the window is resized";
}

async function noBlankFrame() {
  const { x, y, width, height } = await app.box(".page-area");
  const at = [x + width / 2, y + height - 30];
  const took = [];
  for (let i = 0; i < 4; i++) {
    await app.turnTo(app.chat);
    await until("the page to go", 5_000, async () => (await app.view()) === undefined);
    const seen = await app.watch(at, 900, () => app.turnTo("Site"));
    const first = seen.findIndex(isSite);
    if (first < 0 || !seen.slice(0, first).every(isDark) || seen.length > first + 1) fail(`a page came back through ${JSON.stringify(seen)}`);
    took.push(seen[first][3] - 100);
  }
  return `a page comes back with no blank frame, ${took.join(", ")} ms after the click began`;
}

async function menuOverAPage() {
  const area = await app.box(".page-area");
  await app.menu();
  const menu = await app.box(".page-pop");
  const level = menu.y + menu.height / 2;
  await app.shows("the menu over the page", [
    [menu.x + 4, level, await app.colourOf(".page-pop")],
    [menu.x - 6, level, SITE],
    [menu.x + 0.5, menu.y + menu.height - 0.5, SITE],
    [area.x + 20, level, SITE],
  ]);
  await app.eye.ask({ do: "press", window: (await app.view()).handle });
  await app.page.locator(".page-pop").waitFor({ state: "detached", timeout: 5_000 });
  await app.shows("the page where the menu was", [[menu.x + 4, level, SITE]]);
  return "Feresa's menu shows over a live page, and a press in the page closes it";
}

async function dialogOverAPage() {
  const area = await app.box(".page-area");
  const beside = [area.x + 30, area.y + area.height - 60];
  const dialog = app.page.getByRole("dialog", { name: "Clear cookies?" });
  await app.menu();
  const opening = await app.watch(beside, 1_500, async () => {
    await app.page.getByRole("menuitem", { name: "Clear cookies" }).click();
    await dialog.waitFor();
  });
  if (!opening.every(isGreen) || isSite(opening.at(-1))) fail(`the page under the dialog went through ${JSON.stringify(opening)}`);
  same("the page's own window under the dialog", await app.view(), undefined);
  const box = await dialog.boundingBox();
  await app.shows("the dialog", [[box.x + 20, box.y + 6, await app.colourOf('[role="dialog"]')]]);
  const closing = await app.watch(beside, 1_000, async () => {
    await app.page.keyboard.press("Escape");
    await dialog.waitFor({ state: "detached" });
  });
  if (!closing.every(isGreen) || !isSite(closing.at(-1))) fail(`the page came back through ${JSON.stringify(closing)}`);
  await app.isInPlace();
  return "a dialog dims a picture of the page, and the page comes back without a gap";
}

async function cardsOverAPage() {
  await app.menu("Find");
  await app.page.getByRole("textbox", { name: "Find in page" }).fill("needle");
  await app.page.getByText("1 of 2", { exact: true }).waitFor({ timeout: 5_000 });
  await app.page.keyboard.press("Enter");
  await app.page.getByText("2 of 2", { exact: true }).waitFor({ timeout: 5_000 });
  const { url } = (await madePages()).find((page) => page.title === "Site");
  await run(url, "navigator.geolocation.getCurrentPosition(() => {}, ({ code }) => (window.refused = code)); 1", true);
  const question = app.page.getByRole("group", { name: "Question from the page" });
  await question.getByText("wants to know your location").waitFor({ timeout: 10_000 });
  const cards = await app.page.locator(".page-note").evaluateAll((all) =>
    all.map((card) => {
      const { x, y, width, height } = card.getBoundingClientRect();
      return { x, y, width, height };
    }),
  );
  same("the cards over the page", cards.length, 2);
  const colour = await app.colourOf(".page-note");
  const over = [
    ...cards.flatMap(({ x, y, width, height }) => [
      [x + 6, y + height / 2, colour],
      [x + width - 6, y + height / 2, colour],
      [x - 6, y + height / 2, SITE],
    ]),
    [cards[0].x + 40, (cards[0].y + cards[0].height + cards[1].y) / 2, SITE],
  ];
  await app.shows("Find and a question over the page", over);
  await run(url, "addEventListener('mouseup', () => document.documentElement.requestFullscreen(), { once: true }); 1");
  // WebView2 grants it only for a click on the window.
  await app.eye.ask({ do: "click", window: (await app.view()).handle, x: 400, y: 400 });
  await app.shows("both over the page in full screen", [[2, 2, SITE], [20, 200, SITE], ...over]);
  await run(url, "document.exitFullscreen(); 1");
  await app.isInPlace();
  // A card takes no press until it has stood at its place for half a second.
  await sleep(700);
  await question.getByRole("button", { name: "Block" }).click();
  await question.waitFor({ state: "detached", timeout: 5_000 });
  await until("the page to hear No", 5_000, () => run(url, "window.refused === 1"));
  await app.page.getByRole("textbox", { name: "Find in page" }).press("Escape");
  await app.page.locator(".page-note").first().waitFor({ state: "detached", timeout: 5_000 });
  await app.shows("the page where the cards were", cards.map(({ x, y, height }) => [x + 6, y + height / 2, SITE]));
  return "Find and a page's question show as cards over the page, also in full screen, and Block reaches the page";
}

async function updateHeldByText() {
  const staged = async () => (await app.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("update_status"))) !== null;
  await app.turnTo(app.chat);
  await until("the shell to see the staged build", 90_000, staged);
  await sleep(HELD_MS);
  if (!running(app.pid)) fail("the update went in while a field had text in it");
  same("what the owner is told meanwhile", await app.page.getByText("Update ready").count(), 0);
  const before = { pid: app.pid, tabs: await app.tabs() };
  const from = Date.now();
  await run(`${web}/form`, "field.value = ''; 1");
  await until("the update to put itself in", 60_000, async () => !running(before.pid));
  const took = Date.now() - from;
  await app.browser.close().catch(() => {});
  const [next] = runsFromInstall(layout, DESKTOP);
  if (next === undefined) fail("no new window runs from the install folder");
  await app.reach(next.pid, "Updated, nothing was stopped");
  same("the tabs after the update", await app.tabs(), before.tabs);
  await app.turnTo("Tall");
  await until("the page where it was scrolled to", 10_000, () => run(`${web}/tall`, "scrollY === 900"));
  await app.turnTo("Echo");
  await isSignedIn();
  return `a window-only update waits while a field has text, goes in ${took} ms after it is empty, and keeps tabs, scroll and all cookies`;
}

async function closedWithItsSession() {
  if ((await madePages()).length === 0) fail("no page is open to close");
  const core = await Core.open(layout);
  const [{ id: project_id }] = await core.request("project.list", {});
  const [{ title }] = await core.request("session.list", { project_id });
  core.close();
  await app.page.getByRole("option", { name: title }).click({ button: "right" });
  await app.page.getByRole("menuitem", { name: "Delete session" }).click();
  await app.page.getByRole("dialog").getByRole("button", { name: "Delete session" }).click();
  await until("its pages to close", 15_000, async () => (await madePages()).length === 0);
  same("the page's window once its session is gone", await app.view(), undefined);
  return "the pages of a deleted session close with it";
}

async function quit() {
  same("the program in front at the end", (await app.eye.ask({ do: "front" })) === app.pid, false);
  await app.emit("feresa://quit");
  await app.leave();
  await until("every process to end", 15_000, async () => processesNaming(layout.scratch).length === 0, 500).catch((error) =>
    fail(`${error.message}: ${processesNaming(layout.scratch).map(({ pid, name }) => `${name} ${pid}`).join(", ")}`),
  );
  return "nothing is left running after Quit";
}

const steps = [
  nothingBeforeAPage,
  linksInAChat,
  claudeWorks,
  popUp,
  download,
  developerTools,
  restart,
  typeAndStage,
  inTheWindow,
  noBlankFrame,
  menuOverAPage,
  dialogOverAPage,
  cardsOverAPage,
  updateHeldByText,
  closedWithItsSession,
  quit,
];

function writeProject() {
  const page = (title, css) => `<!doctype html><title>${title}</title><link rel=stylesheet href="${css}"><body>`;
  mkdirSync(join(project, "pages"), { recursive: true });
  writeFileSync(join(project, "flat.css"), `body { margin: 0; background: rgb(${FILE}) }`);
  writeFileSync(join(project, "the report #1.html"), page("Report", "flat.css"));
  writeFileSync(join(project, "pages", "plain.html"), page("Plain", "../flat.css"));
}

async function keepEvidence() {
  const to = join(tmpdir(), "feresa-browser-e2e-failed");
  mkdirSync(to, { recursive: true });
  for (const [from, name] of [["window.log", "window.log"], ["data/logs/core.log", "core.log"]])
    if (existsSync(join(layout.scratch, from))) copyFileSync(join(layout.scratch, from), join(to, name));
  if (app?.window) await app.eye.ask({ do: "save", window: app.window, path: join(to, "window.png") }).catch(() => {});
  await app?.page?.screenshot({ path: join(to, "interface.png"), timeout: 5_000 }).catch(() => {});
  console.error(`[browser-e2e] the window as it failed, and its logs: ${to}`);
}

let failed = false;
let server;
const eye = new Eye();
try {
  refuseBesideFeresaDev();
  const reuse = process.argv.includes("--no-build");
  const say = (line) => console.log(`[browser-e2e] ${line}`);
  say(reuse ? "using what target\\next holds" : "building Feresa Dev and the fake claude into target\\next");
  if (!reuse) buildFakeClaude();
  installDev(layout, reuse ? BUILT : buildDev(layout));
  writeProject();
  server = await serve();
  web = `http://127.0.0.1:${server.address().port}`;
  const from = Date.now();
  app = new Feresa(eye);
  await app.start();
  const core = await Core.open(layout);
  await core.request("project.add", { path: project });
  core.close();
  for (const step of steps) {
    const began = Date.now();
    const line = await step().catch((error) => {
      error.message = `${step.name}: ${error.message}`;
      throw error;
    });
    say(`${line} (${((Date.now() - began) / 1000).toFixed(1)} s)`);
    if ((await eye.ask({ do: "front" })) === app.pid) fail(`${step.name} brought Feresa to the front`);
  }
  say(`every step passed in ${Math.round((Date.now() - from) / 1000)} s`);
} catch (error) {
  failed = true;
  console.error(`[browser-e2e] FAILED: ${error.stack ?? error.message}`);
  await keepEvidence();
} finally {
  await app?.browser?.close().catch(() => {});
  eye.close();
  server?.closeAllConnections();
  server?.close();
  await cleanUp(layout);
  process.exit(failed ? 1 : 0);
}
