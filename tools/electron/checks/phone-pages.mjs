// The PC's web pages on the owner's phone: a real core, a real window and a phone over a real connection.

import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { Core, freePort, repo, sleep, until } from "../../e2e-lib.mjs";
import { fail, target, tree, withApp } from "../app.mjs";
import { inPage, reachMain } from "../main-process.mjs";
import { begin, same, WebPage } from "../pages.mjs";

const VIEW = { width: 393, height: 700, scale: 3 };
const HTML = `<!doctype html><title>Trial</title><meta name="viewport" content="width=device-width">
<style>body{margin:0;font:16px sans-serif}input,button{display:block;margin:16px;width:200px;height:44px;font-size:18px}li{height:60px}</style>
<button id="press">Press me</button><input id="name" type="email"><div id="count">0</div><ul id="list"></ul>
<script>
  window.clicks = [];
  addEventListener("click", ({ target, isTrusted }) => clicks.push(target.id + (isTrusted ? "" : " by a script")));
  for (let i = 0; i < 200; i++) list.insertAdjacentHTML("beforeend", "<li>Row " + i + "</li>");
</script>`;

/** The phone's end, which is a test program of the core's that does as it is told. */
class Phone {
  static async open(code) {
    const phone = new Phone();
    const args = ["test", "-q", "-p", "feresa-core", "--test", "phone", "--", "--ignored", "--nocapture", "web::a_phone_worked_from_outside"];
    phone.program = spawn("cargo", args, { cwd: repo, env: { ...process.env, FERESA_TRIAL_CODE: JSON.stringify(code) }, stdio: ["pipe", "pipe", "inherit"] });
    createInterface(phone.program.stdout).on("line", (line) => line.startsWith("phone ") && phone.hear(JSON.parse(line.slice(6))));
    await until("the phone to connect", 300_000, async () => phone.ready);
    return phone;
  }

  id = 1000;
  replies = new Map();
  pictures = [];
  told = [];

  hear(frame) {
    if (frame === null) return void (this.ready = true);
    const { id, body } = frame;
    if (id !== undefined) return void this.replies.set(id, body);
    if (body.event === "web_pages") this.told.push(body.data.pages);
    if (body.event !== "page_picture") return;
    const { page_id, number } = body.data;
    if (this.isOwed) fail("a picture came before the last one was seen");
    this.isOwed = true;
    this.pictures.push(body.data);
    // As long as the way to a phone and back takes.
    setTimeout(() => {
      this.isOwed = false;
      this.fire("picture_seen", { page_id, number });
    }, 20);
  }

  fire(method, params) {
    const id = this.id++;
    this.program.stdin.write(`${JSON.stringify({ id, request: { method, params } })}\n`);
    return id;
  }

  async ask(method, params) {
    const id = this.fire(method, params);
    const { reply, data } = await until(`an answer to ${method}`, 60_000, async () => this.replies.get(id), 10);
    if (reply === "failed") fail(`${method} ${JSON.stringify(params)}: ${data.message}`);
    return data;
  }

  close() {
    this.program.stdin.end();
  }
}

export default async function check(says) {
  const port = await freePort();
  const server = createServer((_request, response) => response.writeHead(200, { "content-type": "text/html" }).end(HTML));
  await new Promise((done) => server.listen(port, "127.0.0.1", done));
  let phone;
  try {
    await withApp(async (app) => {
      const { spawn } = app;
      app.spawn = (env, args) => spawn.call(app, { ...env, FERESA_PHONE_NET: "local" }, args);
      app.isCovered = true;
      const main = await reachMain(app, 45_000);
      await begin(app);
      const page = await WebPage.open(app, `http://127.0.0.1:${port}/`, "Trial");
      const core = await Core.open(app.layout);
      const [session] = await core.request("session.list", {});
      const [thread] = await core.request("thread.list", { session_id: session.id });
      phone = await Phone.open((await core.request("phone.pair_start", {})).code);
      // Playwright makes a page believe it is seen, and then even a minimised window is drawn.
      await app.browser.close();
      await inWindow(main, "0");
      await all(main, phone, page.id, thread.id, port, says);
      await ends(app, main, phone, page.id, thread.id, port, says);
    });
  } finally {
    phone?.close();
    server.close();
  }
}

const inWindow = async (main, work) => {
  await main(`(electron) => { const window = electron.BrowserWindow.getAllWindows()[0]; ${work}; }`);
  await sleep(800);
};
const inFeresa = (main, script) => main((electron, script) => electron.BrowserWindow.getAllWindows()[0].webContents.executeJavaScript(script), script);

async function all(main, phone, page, thread, port, says) {
  const here = (script) => inPage(main, `:${port}`, script);
  const size = () => here("JSON.stringify([innerWidth, innerHeight, devicePixelRatio, navigator.maxTouchPoints])");
  const use = (act) => phone.ask("use_page", { thread_id: thread, page_id: page, act });
  const middle = async (id) => JSON.parse(await here(`(({ x, y, width, height }) => JSON.stringify({ x: x + width / 2, y: y + height / 2 }))(document.getElementById('${id}').getBoundingClientRect())`));
  const front = (what) => inFeresa(main, `void [...document.querySelectorAll('[role="tab"]')].${what === "page" ? "at(-1)" : "at(0)"}.click()`);

  const places = {
    "in front, covered": async () => {},
    "behind the chat": () => front("chat"),
    "behind the chat, minimised": () => inWindow(main, "window.minimize()"),
    "in front, minimised": async () => {
      await inWindow(main, "window.restore(); window.showInactive()");
      await front("page");
      await sleep(500);
      await inWindow(main, "window.minimize()");
    },
    "in front, in the tray": () => inWindow(main, "window.restore(); window.showInactive(); window.hide()"),
    "behind the chat, in the tray": async () => {
      await front("chat");
      await sleep(500);
    },
  };
  for (const [where, go] of Object.entries(places)) {
    await go();
    await sleep(500);
    await here("scrollTo(0, 0); clicks.length = 0; document.getElementById('name').value = ''; document.activeElement.blur(); 0");
    const before = await size();
    phone.told.length = 0;
    phone.pictures.length = 0;
    const began = Date.now();
    await phone.ask("look", { at: { at: "page", thread_id: thread, page_id: page, ...VIEW } });
    await until(`a picture ${where}`, 15_000, async () => phone.pictures.length > 0, 10);
    const first = Date.now() - began;
    same("what is told first", [phone.told[0].window, phone.told[0].shown], [true, page]);
    same(`the page's size ${where}`, JSON.parse(await size()).slice(0, 3), [VIEW.width, VIEW.height, VIEW.scale]);

    await use({ act: "tap", ...(await middle("press")) });
    await use({ act: "tap", ...(await middle("name")) });
    same(`what was tapped ${where}`, await here("clicks.join()"), "press,name");
    await until("the field to be told", 5_000, async () => phone.told.at(-1).tabs.find(({ id }) => id === page).field === "email");
    await use({ act: "type", text: "zoë@example.comm" });
    await use({ act: "press", key: "backspace" });
    await until(`the text ${where}`, 5_000, async () => (await here("document.getElementById('name').value")) === "zoë@example.com");
    await use({ act: "scroll", x: 200, y: 500, dx: 0, dy: -300 });
    await until(`the page to scroll ${where}`, 5_000, async () => Math.abs((await here("scrollY")) - 300) <= 2).catch(async () => fail(`${where} it scrolled to ${await here("scrollY")}`));

    const moving = phone.pictures.length;
    await here("window.moves = setInterval(() => document.getElementById('count').textContent++, 30); scrollTo(0, 0)");
    await sleep(3_000);
    // The mark in a field blinks.
    await here("clearInterval(moves); document.activeElement.blur()");
    const rate = (phone.pictures.length - moving) / 3;
    if (rate < 4) fail(`${where} only ${rate} pictures a second came`);
    await sleep(1_000);
    const still = phone.pictures.length;
    await sleep(1_500);
    if (phone.pictures.length > still + 1) fail(`${where} ${phone.pictures.length - still} pictures came of a page that stands still`);

    const data = Buffer.from(phone.pictures.at(-1).data, "base64");
    writeFileSync(join(target, `phone-page ${where}.jpg`), data);
    await phone.ask("look", {});
    await until(`the size to be back ${where}`, 5_000, async () => (await size()) === before).catch(async () => fail(`${where} the size was ${before} and is ${await size()}`));
    says(`${where}: a picture after ${first} ms, ${rate.toFixed(1)} a second, ${Math.round(data.length / 1024)} KB; tap, type and scroll land; the size is back`);
  }
}

/** The interface's process ends while the phone looks, and then the core. */
async function ends(app, main, phone, page, thread, port, says) {
  const size = () => inPage(main, `:${port}`, "JSON.stringify([innerWidth, innerHeight, devicePixelRatio])");
  const isPhones = async () => (await size().catch(() => "")) === JSON.stringify([VIEW.width, VIEW.height, VIEW.scale]);
  await inWindow(main, "window.showInactive()");
  await inFeresa(main, `void [...document.querySelectorAll('[role="tab"]')].at(-1).click()`);
  await sleep(500);
  await phone.ask("look", { at: { at: "page", thread_id: thread, page_id: page, ...VIEW } });
  await until("the phone's size", 5_000, isPhones);

  phone.told.length = 0;
  await inWindow(main, "window.webContents.forcefullyCrashRenderer()");
  await until("the phone to hear that the window went", 10_000, async () => phone.told.some(({ window }) => !window));
  phone.pictures.length = 0;
  await until("a picture from the interface that came back", 30_000, async () => phone.pictures.length > 0 && phone.told.at(-1).window && (await isPhones()));
  says("it goes on by itself once the window has its interface back");

  const [core] = tree(app.window.pid).filter(({ name }) => name === "feresa-core.exe");
  if (core === undefined) fail("the window's core is not there");
  process.kill(core.pid);
  // The interface that came back may have other panels open, and with them another place for the page.
  const place = () => inFeresa(main, `(({ width, height }) => JSON.stringify([Math.round(width), Math.round(height), devicePixelRatio]))(document.querySelector(".web-page.is-front").getBoundingClientRect())`);
  await until("the page to fill its place without the core", 10_000, async () => (await size()) === (await place())).catch(async () =>
    fail(`without the core the page is ${await size()} in a place of ${await place()}`),
  );
  says("the page has its size back when the core dies");
}
