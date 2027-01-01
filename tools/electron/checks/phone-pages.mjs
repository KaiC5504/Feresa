// The PC's web pages on the owner's phone: a real core, a real window and a phone over a real connection.

import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { createServer } from "node:http";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { Core, freePort, repo, sleep, until } from "../../e2e-lib.mjs";
import { fail, target, tree, withApp } from "../app.mjs";
import { inPage, reachMain } from "../main-process.mjs";
import { begin, same, WebPage } from "../pages.mjs";

const VIEW = { width: 393, height: 700, scale: 3 };
const COLOUR = [30, 160, 30];
const HTML = `<!doctype html><title>Trial</title><meta name="viewport" content="width=device-width">
<style>body{margin:0;font:16px sans-serif;background:rgb(${COLOUR})}input,button{display:block;margin:16px;width:200px;height:44px;font-size:18px}li{height:60px}</style>
<button id="press">Press me</button><input id="name" type="email"><div id="count">0</div><ul id="list"></ul>
<script>
  window.clicks = [];
  addEventListener("click", ({ target, isTrusted }) => clicks.push(target.id + (isTrusted ? "" : " by a script")));
  for (let i = 0; i < 200; i++) list.insertAdjacentHTML("beforeend", "<li>Row " + i + "</li>");
</script>`;

/** What the browser draws or asks outside of the page. */
const asksOf = (port) => `<!doctype html><title>Asks</title><meta name="viewport" content="width=device-width">
<style>body{margin:0 0 900px;font:16px sans-serif}button,select,iframe,input{display:block;margin:6px;width:240px;height:30px;border:0;box-sizing:border-box}</style>
<label>Size <select id="size" onchange="told('size ' + this.value + ' ' + event.bubbles)"><option hidden>Pick one</option><option>Small</option><optgroup label="Big"><option>Large</option><option disabled>Huge</option></optgroup></select></label>
<iframe id="own" srcdoc="<body style='margin:0'><select id=s style='width:240px;height:40px' onchange='parent.heard.push(&quot;own &quot; + value)'><option>One<option>Two</select>"></iframe>
<iframe id="away" style="height:40px" src="http://localhost:${port}/frame"></iframe>
<button id="alert" style="margin-top:0" onclick="alert('Hello'); told('alerted')">Alert</button><button id="confirm" onclick="told('confirmed ' + confirm('Really?'))">Confirm</button>
<button id="prompt" onclick="told('prompted ' + prompt('Name?', 'Ann'))">Prompt</button>
<button id="choose" onclick="file.click()">Choose</button><input id="file" type="file" multiple accept=".txt, image/*" style="display:none" onchange="Promise.all([...files].map(async (one) => one.name + '=' + await one.text())).then((all) => told('files ' + all))">
<button id="sure" onclick="if (confirm('Replace it?')) file.click()">Replace</button><button id="busy" onclick="for (const until = Date.now() + 1500; Date.now() < until; ); told('busy')">Busy</button>
<input id="day" type="date" value="2027-01-11" min="2027-01-04" step="7" required aria-label="Arrives" onchange="told('day ' + this.value)">
<input id="time" type="time" style="display:none" onchange="told('time ' + this.value)"><button id="clock" onclick="time.showPicker()">Clock</button>
<label id="paint" style="display:block;height:30px">Paint<input id="colour" type="color" value="#ff8800" style="position:absolute;width:1px;height:1px;opacity:0" oninput="told('colour ' + this.value)"></label>
<select id="some" multiple size="2" style="height:50px" onchange="told('some ' + [...this.selectedOptions].map((one) => one.text))"><option selected>Ann<option disabled selected>Ben<option>Cy<option>Di</select>
<button id="folder" onclick="whole.click()">Folder</button><input id="whole" type="file" webkitdirectory style="display:none" onchange="told('folder ' + [...files].map((one) => one.webkitRelativePath).sort())">
<button id="open" onclick="if (!this.dataset.asks || confirm('Leave it?')) showOpenFilePicker({ multiple: true, types: [{ accept: { 'text/plain': ['.txt', '.md'] } }] }).then(async (all) => told('opened ' + (await Promise.all(all.map(async (one) => (one instanceof FileSystemFileHandle) + one.name + '=' + (await (await one.getFile()).text())))))).catch(({ name, message }) => told('not opened ' + name + (name === 'AbortError' ? '' : message)))">Open</button>
<dialog id="over" style="margin:0;padding:0;border:0"><button id="top" style="margin:0" onclick="showOpenFilePicker().then(([one]) => told('over ' + one.name)).catch(({ name }) => told('nothing over ' + name))">Over</button></dialog>
<button id="sign" onclick="window.open('/signin', 'signin', 'width=400,height=500')">Sign in</button>
<script>window.heard = []; const told = (what) => heard.push(what); addEventListener("message", ({ data }) => told(data));</script>`;
const FRAME = `<!doctype html><body style="margin:0"><select style="width:240px;height:40px" onchange="parent.postMessage('away ' + value, '*')"><option>Red<option>Blue</select><div style="height:400px"></div>
<script>onscroll = () => scrollY === 60 && parent.postMessage("scrolled", "*")</script>`;
const SIGN_IN = `<!doctype html><title>Sign in there</title><meta name="viewport" content="width=device-width"><body style="margin:0;background:rgb(32,96,192)">
<input id="user" style="display:block;margin:8px;width:240px;height:40px"><button id="done" style="display:block;margin:8px;width:240px;height:40px" onclick="opener.postMessage('signed in ' + user.value, '*'); window.close()">Done</button>`;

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

/** Each in a program of its own: after the tray Chromium finds the window beyond every screen, and lets no list open there. `phone-pages.asks` runs one alone. */
export const parts = {
  uses: (says) => check(says, [uses]),
  asks: (says) => check(says, [asks]),
  ends: (says) => check(says, [ends]),
};

async function check(says, parts) {
  const port = await freePort();
  const server = createServer((request, response) => response.writeHead(200, { "content-type": "text/html" }).end({ "/asks": asksOf(port), "/frame": FRAME, "/signin": SIGN_IN }[request.url] ?? HTML));
  await new Promise((done) => server.listen(port, "127.0.0.1", done));
  let phone;
  try {
    await withApp(async (app) => {
      const { spawn } = app;
      app.spawn = (env, args) => spawn.call(app, { ...env, FERESA_PHONE_NET: "local" }, args);
      app.isCovered = true;
      // As on a monitor with colours far from sRGB, whatever this one is.
      app.flags = ["--force-color-profile=color-spin-gamma24"];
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
      for (const part of parts) await part({ app, main, phone, page: page.id, thread: thread.id, port, says });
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

async function uses({ main, phone, page, thread, port, says }) {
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
    const seen = await main((electron, data) => {
      const image = electron.nativeImage.createFromBuffer(Buffer.from(data, "base64"));
      const { width, height } = image.getSize();
      const at = 4 * (Math.floor(height * 0.8) * width + width - 20);
      return [...image.toBitmap().subarray(at, at + 3)].reverse();
    }, phone.pictures.at(-1).data);
    if (seen.some((part, i) => Math.abs(part - COLOUR[i]) > 12)) fail(`${where} the page shows ${seen}, not ${COLOUR}`);
    await phone.ask("look", {});
    await until(`the size to be back ${where}`, 5_000, async () => (await size()) === before).catch(async () => fail(`${where} the size was ${before} and is ${await size()}`));
    says(`${where}: a picture after ${first} ms, ${rate.toFixed(1)} a second, ${Math.round(data.length / 1024)} KB; tap, type and scroll land; the size is back`);
  }
}

const TAP_ANSWERS_WITHIN = 2_000;

async function asks({ main, phone, thread, port, says }) {
  await inWindow(main, "window.showInactive()");
  const { page_id: page } = await phone.ask("open_page", { thread_id: thread, url: `http://127.0.0.1:${port}/asks` });
  const at = `127.0.0.1:${port}/asks`;
  const look = (of, height = VIEW.height) => phone.ask("look", { at: { at: "page", thread_id: thread, page_id: of, ...VIEW, height } });
  await look(page);
  const here = (script) => inPage(main, at, script);
  await until("the page that asks", 15_000, async () => (await here("document.readyState + innerWidth")) === `complete${VIEW.width}`);
  const use = (act, of = page) => phone.ask("use_page", { thread_id: thread, page_id: of, act });
  const places = JSON.parse(await here(`JSON.stringify(Object.fromEntries([...document.querySelectorAll("[id]")].map((one) => [one.id, one.getBoundingClientRect()]).map(([id, r]) => [id, { x: r.x + r.width / 2, y: r.y + r.height / 2 }])))`));
  const tab = () => phone.told.at(-1).tabs.find(({ id }) => id === page);
  const asked = (what) => until(`${what} on the phone`, 5_000, async () => tab()?.ask, 10);
  const answer = async (reply, id) => {
    await use({ act: "answer", ask: id, reply });
    await until("the question to be over", 5_000, async () => tab().ask === undefined, 10);
  };
  const heard = async (wanted) => {
    await until(`the page to hear "${wanted}"`, 5_000, async () => (await here("heard.at(-1)")) === wanted).catch(async () => fail(`the page heard ${JSON.stringify(await here("heard"))}, not "${wanted}"`));
    await here("heard.length = 0");
  };
  const tap = async (id) => {
    const began = Date.now();
    await use({ act: "tap", ...places[id] });
    if (Date.now() - began > TAP_ANSWERS_WITHIN) fail(`the tap on ${id} was answered after ${Date.now() - began} ms`);
  };

  const isOpen = () => here("document.getElementById('size').matches(':open')");
  const front = (find) => inFeresa(main, `void [...document.querySelectorAll('[role="tab"]')].${find}.click()`);
  const showAsks = () => front('find((tab) => tab.textContent.includes("Asks"))');
  await showAsks();
  await sleep(500);
  const press = async (type) =>
    main(
      (_, at, type, { x, y }, scale) => {
        const page = globalThis.pageAt(at);
        return page.debugger.sendCommand("Input.dispatchMouseEvent", { type, x: x * scale, y: y * scale, button: "left", buttons: 1, clickCount: 1 });
      },
      at,
      type,
      places.size,
      VIEW.scale / (await inFeresa(main, "devicePixelRatio")),
    );
  await press("mousePressed");
  await until("a list that is open to be seen as one", 5_000, isOpen);
  await press("mouseReleased");
  await here("document.getElementById('size').blur()");
  await until("that list to close", 5_000, async () => !(await isOpen()));

  await tap("size");
  const list = await asked("the list");
  same("the list", list.what, {
    kind: "list",
    title: "Size",
    options: [
      { text: "Small", chosen: false, disabled: false },
      { text: "Large", group: "Big", chosen: false, disabled: false },
      { text: "Huge", group: "Big", chosen: false, disabled: true },
    ],
    several: false,
  });
  if (await isOpen()) fail("the list is open on the PC too");
  await answer({ reply: "pick", at: 1 }, list.id);
  await heard("size Large true");
  await tap("size");
  const again = await asked("the list again");
  same("what is chosen now", again.what.options.map(({ chosen }) => chosen), [false, true, false]);
  await answer({ reply: "no" }, again.id);
  same("the list that was put away", await here("size.value + heard.length"), "Large0");
  for (const [frame, second] of [["own", "own Two"], ["away", "away Blue"]]) {
    await tap(frame);
    await answer({ reply: "pick", at: 1 }, (await asked(`the list in the frame ${frame}`)).id);
    await heard(second);
  }
  await tap("size");
  const kept = await asked("the list a new look is to keep");
  phone.told.length = 0;
  await look(page, 500);
  await until("the page's new height", 5_000, async () => (await here("innerHeight")) === 500);
  await until("the same list on a new look", 5_000, async () => phone.told.length > 0 && tab().ask?.id === kept.id);
  await answer({ reply: "pick", at: 0 }, kept.id);
  await heard("size Small true");
  await look(page);
  await until("the page's own height", 5_000, async () => (await here("innerHeight")) === VIEW.height);
  await here("size.onmousedown = () => { for (const until = Date.now() + 700; Date.now() < until; ); }; 0");
  await tap("size");
  await answer({ reply: "no" }, (await asked("the list of a page that is busy")).id);
  await here("size.onmousedown = null; 0");
  // Its answer comes too late to end the listener.
  await use({ act: "tap", ...places.busy });
  await heard("busy");
  await sleep(1_000);
  await press("mousePressed");
  await until("a list to open on the PC after a tap that kept the page busy", 5_000, isOpen);
  await press("mouseReleased");
  await here("size.blur()");
  await until("that list to close again", 5_000, async () => !(await isOpen()));
  await use({ act: "scroll", ...places.away, dx: 0, dy: -60 });
  await heard("scrolled");
  await use({ act: "scroll", ...places.away, dx: 0, dy: -600 });
  await sleep(500);
  await use({ act: "scroll", ...places.away, dx: 0, dy: -60 });
  await until("the page to scroll on where its frame ends", 5_000, async () => Math.abs((await here("scrollY")) - 60) <= 2);
  await here("scrollTo(0, 0)");
  says("lists, in frames too, open on the phone alone, and what is picked lands");

  await tap("alert");
  const alert = await asked("the alert");
  same("the alert", alert.what, { kind: "words", title: `127.0.0.1:${port} says`, text: "Hello", yes: "OK" });
  if (!(await inFeresa(main, "document.querySelector('.page-box-over') !== null"))) fail("the alert does not show on the PC");
  await answer({ reply: "yes" }, alert.id);
  await heard("alerted");
  if (await inFeresa(main, "document.querySelector('.page-box-over') !== null")) fail("the alert still shows on the PC");
  for (const [reply, wanted] of [["yes", "confirmed true"], ["no", "confirmed false"]]) {
    await tap("confirm");
    await answer({ reply }, (await asked("the question")).id);
    await heard(wanted);
  }
  await tap("prompt");
  const prompt = await asked("the prompt");
  same("the prompt", [prompt.what.value, prompt.what.no], ["Ann", "Cancel"]);
  await answer({ reply: "text", text: "Zoë" }, prompt.id);
  await heard("prompted Zoë");
  await tap("alert");
  await asked("an alert that is there when the phone looks again");
  phone.told.length = 0;
  await look(page);
  await until("the alert to be told to a new look", 5_000, async () => phone.told.length > 0 && tab().ask !== undefined);
  await answer({ reply: "yes" }, tab().ask.id);
  await heard("alerted");
  says("an alert, a question and a prompt are answered from the phone, and no tap waits for them");

  await tap("choose");
  const files = await asked("the file picker");
  same("the file picker", files.what, { kind: "files", several: true, accepts: [".txt", "image/*"], folder: false });
  const sent = [["one.txt", "first"], ["two.txt", "second"]].map(([name, text]) => ({ file_id: randomUUID(), name, text }));
  for (const { text, ...file } of sent) await phone.ask("page_file_part", { ...file, at: 0, data: Buffer.from(text).toString("base64") });
  await answer({ reply: "files", files: sent.map(({ file_id }) => file_id) }, files.id);
  await heard("files one.txt=first,two.txt=second");
  await tap("choose");
  await answer({ reply: "no" }, (await asked("the file picker again")).id);
  same("the files after none was picked", await here("file.files.length"), 2);
  await tap("sure");
  const sure = await asked("the question before the files");
  await sleep(1_500);
  await use({ act: "answer", ask: sure.id, reply: { reply: "yes" } });
  await until("the file picker after a question", 5_000, async () => tab().ask?.what.kind === "files");
  await answer({ reply: "no" }, tab().ask.id);
  says("files of the phone reach the page, also after a question");

  await tap("day");
  const day = await asked("the date");
  same("the date", day.what, { kind: "moment", title: "Arrives", of: "date", value: "2027-01-11", min: "2027-01-04", step: 7, from: "2027-01-04", required: true });
  if (await here("day.matches(':open')")) fail("the calendar is open on the PC too");
  await answer({ reply: "text", text: "2027-01-18" }, day.id);
  await heard("day 2027-01-18");
  for (const text of ["13:45", ""]) {
    await tap("clock");
    const time = await asked("the time a button opens");
    same("the time", [time.what.of, time.what.value, time.what.step, time.what.required], ["time", text === "" ? "13:45" : "", 60, false]);
    await answer({ reply: "text", text }, time.id);
    await heard(`time ${text}`);
  }
  await tap("paint");
  const colour = await asked("the colour");
  same("the colour", colour.what, { kind: "color", title: "Paint", value: "#ff8800" });
  if (await here("colour.matches(':open')")) fail("the colours are open on the PC too");
  await answer({ reply: "text", text: "#0088ff" }, colour.id);
  await heard("colour #0088ff");
  await tap("day");
  await answer({ reply: "no" }, (await asked("the date again")).id);
  same("the date that was put away", await here("day.value + heard.length"), "2027-01-180");
  says("dates, times and colours open on the phone alone, by a label or a button too");

  await tap("some");
  const some = await asked("the list of several");
  same("the list of several", [some.what.several, some.what.options.map(({ chosen }) => chosen)], [true, [true, true, false, false]]);
  await answer({ reply: "picks", at: [1, 2, 3] }, some.id);
  await heard("some Ben,Cy,Di");
  await tap("some");
  await answer({ reply: "picks", at: [] }, (await asked("the list of several again")).id);
  await heard("some Ben");
  says("a list of several takes all its picks, and keeps what cannot be changed");

  const trip = randomUUID();
  for (const [folders, name] of [[["Trip"], "plan.txt"], [["Trip", "Day 1"], "photo.jpg"]]) await phone.ask("page_file_part", { file_id: trip, folders, name, at: 0, data: "" });
  await tap("folder");
  const folder = await asked("the folder picker");
  same("the folder picker", folder.what, { kind: "files", several: false, accepts: [], folder: true });
  await answer({ reply: "files", files: [trip] }, folder.id);
  await heard("folder Trip/Day 1/photo.jpg,Trip/plan.txt");
  await tap("open");
  const open = await asked("the newer file picker");
  same("the newer file picker", open.what, { kind: "files", several: true, accepts: ["text/plain", ".txt", ".md"], folder: false });
  await answer({ reply: "files", files: sent.map(({ file_id }) => file_id) }, open.id);
  await heard("opened trueone.txt=first,truetwo.txt=second");
  await here("document.getElementById('open').dataset.asks = 1; 0");
  await tap("open");
  await use({ act: "answer", ask: (await asked("the question before the newer picker")).id, reply: { reply: "yes" } });
  await until("the newer file picker after a question", 5_000, async () => tab().ask?.what.kind === "files");
  await answer({ reply: "no" }, tab().ask.id);
  await heard("not opened AbortError");
  await here("over.showModal()");
  await use({ act: "tap", x: 120, y: 20 });
  const over = await asked("the newer picker of a dialog");
  same("the newer picker of a dialog", [over.what.accepts, over.what.several], [[], false]);
  await answer({ reply: "files", files: [sent[0].file_id] }, over.id);
  await heard("over one.txt");
  same("what the drop left in the page", await here("document.querySelectorAll('[popover]').length"), 0);
  await use({ act: "tap", x: 120, y: 20 });
  await asked("the newer picker of a dialog again");
  await use({ act: "tap", x: 300, y: 600 });
  await heard("nothing over AbortError");
  await here("over.close()");
  says("folders and the newer file picker get what the phone gives, and hear when it gives nothing");

  for (const [where, go] of Object.entries({
    "behind the chat": () => front("at(0)"),
    "in front": showAsks,
    "in front, then minimised": async () => {},
    minimised: () => inWindow(main, "window.minimize()"),
  })) {
    await go();
    await sleep(500);
    phone.pictures.length = 0;
    await tap("sign");
    const popup = await until(`the sign-in window ${where}`, 10_000, async () => {
      const { shown } = phone.told.at(-1);
      return shown !== page && shown;
    });
    await look(popup);
    const there = (script) => inPage(main, `127.0.0.1:${port}/signin`, script);
    await until(`the sign-in at the phone's size ${where}`, 10_000, async () => (await there("innerWidth + 'x' + innerHeight")) === `${VIEW.width}x${VIEW.height}`).catch(async () => fail(`${where} the sign-in is ${await there("innerWidth + 'x' + innerHeight")}`));
    const pictured = () => until(`a picture of the sign-in ${where}`, 5_000, async () => phone.pictures.findLast(({ page_id }) => page_id === popup));
    await pictured();
    if (where === "in front") {
      await look(page);
      await until("the sign-in to have its own size again", 5_000, async () => (await there("innerWidth")) !== VIEW.width);
      await sleep(1_000);
      same("the windows once the phone looks elsewhere", await main((electron) => electron.BrowserWindow.getAllWindows().length), 1);
      await look(popup);
      await until("the sign-in at the phone's size again", 5_000, async () => (await there("innerWidth")) === VIEW.width);
    }
    if (where.includes("then")) await inWindow(main, "window.minimize()");
    await sleep(1_500);
    const picture = await pictured();
    writeFileSync(join(target, `phone-popup ${where}.jpg`), Buffer.from(picture.data, "base64"));
    const seen = await main((electron, data) => {
      const image = electron.nativeImage.createFromBuffer(Buffer.from(data, "base64"));
      const { width, height } = image.getSize();
      const bits = image.toBitmap();
      const colour = (x, y) => [...bits.subarray((y * width + x) * 4, (y * width + x) * 4 + 3)].reverse();
      return { width, height, edges: [colour(2, 2), colour(width - 3, height >> 1), colour(width >> 1, height - 3)] };
    }, picture.data);
    if (seen.edges.some((colour) => colour.some((part, at) => Math.abs(part - [32, 96, 192][at]) > 12))) fail(`${where} the sign-in's picture is ${JSON.stringify(seen)}`);
    if (Math.abs(seen.height / seen.width - VIEW.height / VIEW.width) > 0.02 || seen.width < VIEW.width * (where === "in front" ? 1 : VIEW.scale) - 4) fail(`${where} the sign-in's picture is ${seen.width}x${seen.height}`);
    const spot = async (id) => JSON.parse(await there(`(({ x, y, width, height }) => JSON.stringify({ x: x + width / 2, y: y + height / 2 }))(document.getElementById('${id}').getBoundingClientRect())`));
    const [user, done] = [await spot("user"), await spot("done")];
    await use({ act: "tap", ...user }, popup);
    await use({ act: "type", text: "ann" }, popup);
    await until(`what is typed into the sign-in ${where}`, 5_000, async () => (await there("user.value")) === "ann");
    await use({ act: "tap", ...done }, popup);
    await until(`the phone to be back at the page ${where}`, 10_000, async () => phone.told.at(-1).shown === page);
    await look(page);
    await heard("signed in ann");
    says(`a sign-in window ${where}: ${seen.width} x ${seen.height} pixels, used from the phone, and back at its page once it closes`);
  }
  await inWindow(main, "window.restore(); window.showInactive()");
  await use({ act: "close" });
  await phone.ask("look", {});
}

/** The interface's process ends while the phone looks, and then the core. */
async function ends({ app, main, phone, page, thread, port, says }) {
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
