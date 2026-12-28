// The tests, each on one app. What they are follows ADEMark (https://ademark.dev); docs/benchmark.md says where not.

import { join } from "node:path";
import { ps } from "../e2e-lib.mjs";
import { freePort, home, median, now, Page, place, shown, sleep, until } from "./lib.mjs";

const PROBE = "q";
const TYPED_EVERY_MS = 250;
const LONG_TURNS = 1_000;

/** Waits for a quieter PC, but not for ever, and says how busy it was. */
export async function quiet(host, below = 45, ms = 60_000) {
  const end = now() + ms;
  for (;;) {
    const load = await host.load(1_000);
    if (load < below || now() > end) return Math.round(load);
    await sleep(1_000);
  }
}

export class Bench {
  constructor(app, host, replay, root) {
    Object.assign(this, { app, host, replay, root });
  }

  async start() {
    this.home = home(this.root, this.replay.address);
    const port = await freePort();
    const { app } = this;
    const env = { ...this.home.env, ...(app.env?.(this.home) ?? {}) };
    const { pid, began } = await this.host.start(join(place, app.exe), [`--remote-debugging-port=${port}`], this.home.project, env);
    this.pid = pid;
    this.page = await Page.open(port, app.isPage);
    return began;
  }

  /** Ends the window and what draws it, and leaves what the app keeps running without it. */
  async closeWindow() {
    this.page.close();
    if (!this.app.isInTray) {
      await this.host.ask("close");
      const isGone = await until("the app to end", 15_000, async () => !(await this.host.sample()).all.some(({ pid }) => pid === this.pid)).catch(() => false);
      if (isGone) return sleep(2_000);
      console.warn(`${this.app.name} did not end when closed`);
    }
    // What an app keeps running in the background can have the same file name; only Chromium's own parts say their type.
    const pids = (await this.host.sample()).all.map(({ pid }) => pid);
    const parts = ps(`Get-CimInstance Win32_Process | Where-Object { $_.ProcessId -in ${pids.join(",")} -and $_.CommandLine -match ' --type=' } | ForEach-Object { $_.ProcessId }`);
    await this.host.ask("kill", { pids: [this.pid, ...parts.split(/\s+/).filter(Boolean).map(Number)] });
    await sleep(1_500);
  }

  async stop() {
    this.page?.close();
    const { left } = await this.host.ask("end");
    if (left > 0) throw new Error(`${left} programs of ${this.app.name} did not end`);
  }

  async see(selector, text, mode, ms = 20_000) {
    const at = await this.page.run(shown, selector, text, mode, ms);
    if (at === null) throw new Error(`${this.app.name}: "${text}" (${mode}) not seen in ${selector} in ${ms} ms`);
    return at;
  }

  async clear() {
    if (this.app.clear) return this.app.clear(this.page);
    await this.page.key("a", { code: "KeyA", vk: 65, modifiers: 2 });
    await this.page.key("Delete", { vk: 46 });
  }

  /** An empty new chat, seen in front: until it is, the one before still takes what is typed. */
  async fresh() {
    const { app, page } = this;
    const before = await page.run(text, app.says);
    await app.newChat(page);
    if (before === "") await sleep(1_500);
    else await until("the chat before to go", 20_000, async () => (await page.run(text, app.says)) !== before, 20);
    await until("an empty message box", 15_000, () => page.run(isEmpty, app.box));
  }

  /** A chat with one answer in it. */
  async chat(mark, ms) {
    await this.fresh();
    await this.ask(`mark ${mark}`, mark, ms);
  }

  async ask(text, mark, ms = 30_000) {
    const seen = this.see(this.app.says, mark, "says", ms);
    await this.app.send(this.page, text);
    const at = await seen;
    await this.rests();
    return at;
  }

  rests(ms = 60_000) {
    return until("the end of the turn", ms, async () => !(await this.page.sees(this.app.busy)));
  }

  /** From the program's start until a key typed shows in the message box. */
  async startTime(run) {
    const began = await this.start();
    const { app } = this;
    const again = (work) => until("the first page", 60_000, work, 5);
    const first = await again(() => this.see(app.startsIn ?? app.box, "", "says", 60_000));
    const probe = `z${run}z`;
    const echo = this.see(app.box, probe, "box", 30_000);
    let isSeen = false;
    void echo.then(() => (isSeen = true), () => {});
    for (let i = 0; !isSeen && i < 100; i++) {
      await this.page.run((selector) => document.querySelector(selector)?.focus(), app.box);
      if (!(await this.page.run(has, app.box, probe))) await this.page.type(probe);
      await sleep(50);
    }
    const typed = await echo;
    await this.clear();
    return { shown: first - began, ready: typed - began };
  }

  /** The keys' way to the screen, one by one. */
  async typing(count) {
    const { box } = this.app;
    await this.page.run((selector) => document.querySelector(selector)?.focus(), box);
    await this.clear();
    const all = [];
    for (let i = 1; i <= count; i++) {
      const next = sleep(TYPED_EVERY_MS * (0.8 + Math.random() * 0.4));
      const seen = this.page.run(shown, box, PROBE.repeat(i), "box", 2_000);
      const at = now();
      await this.page.send("Input.dispatchKeyEvent", { type: "keyDown", key: PROBE, code: "KeyQ", windowsVirtualKeyCode: 81, text: PROBE });
      await this.page.send("Input.dispatchKeyEvent", { type: "keyUp", key: PROBE, code: "KeyQ", windowsVirtualKeyCode: 81 });
      const drawn = await seen;
      all.push(drawn === null ? null : drawn - at);
      await next;
    }
    await this.clear();
    return all;
  }

  /** What all of the app's programs use over `ms`, looked at every `every` ms. */
  async uses(ms, every = 1_000) {
    const taken = [];
    for (const end = now() + ms; now() < end; await sleep(every)) taken.push(await this.host.sample());
    const sums = taken.map(({ all }) => {
      const agents = under(all, this.app.agents ?? /^claude\.exe$/i);
      const of = (list) => list.reduce((sum, one) => sum + one.private, 0) / 1024 / 1024;
      const own = all.filter(({ pid }) => !agents.has(pid));
      return { all: of(all), app: of(own), commit: own.reduce((sum, one) => sum + one.commit, 0) / 1024 / 1024 };
    });
    // Programs that came or went in between are left out of the processor time: nothing says how much of theirs fell in it.
    const [first, last] = [taken[0], taken.at(-1)];
    const agents = under(last.all, this.app.agents ?? /^claude\.exe$/i);
    let [whole, own] = [0, 0];
    for (const one of last.all) {
      const before = first.all.find(({ pid, name }) => pid === one.pid && name === one.name);
      if (!before) continue;
      whole += one.cpu - before.cpu;
      if (!agents.has(one.pid)) own += one.cpu - before.cpu;
    }
    const wall = last.at - first.at;
    return { mbAll: sums.map((one) => one.all), mbApp: sums.map((one) => one.app), commit: median(sums.map((one) => one.commit)), cpuAll: (100 * whole) / wall, cpuApp: (100 * own) / wall, programs: last.all.length };
  }

  async newSession() {
    await this.app.openChat(this.page, 0);
    await this.see(this.app.says, "A0", "says");
    await sleep(700);
    const seen = this.page.run(newAt, this.app.says, "A0", this.app.box, 10_000);
    const at = now();
    await this.app.newChat(this.page);
    const drawn = await seen;
    if (drawn === null) throw new Error(`${this.app.name}: no new chat in 10 s`);
    return drawn - at;
  }

  async firstWord(mark) {
    const { app, page } = this;
    await sleep(600);
    const seen = this.see(app.says, mark, "says", 60_000);
    let at;
    let presses = 0;
    const enter = page.enter;
    page.enter = (...given) => {
      at ??= now();
      presses++;
      return enter.apply(page, given);
    };
    await app.send(page, `mark ${mark}`).finally(() => delete page.enter);
    const drawn = await seen;
    const asked = this.replay.requests.findLast(({ said }) => said === `mark ${mark}`).at;
    await this.rests();
    return { whole: drawn - at, before: asked - at, after: drawn - asked, presses };
  }

  async longChat() {
    await this.fresh();
    for (let i = 1; i <= LONG_TURNS; i++) await this.ask(`mark L${String(i).padStart(4, "0")}`, `L${String(i).padStart(4, "0")}`, 60_000);
  }
}

/** The pids of the programs `names` matches and of all they started. */
function under(all, names) {
  const found = new Set(all.filter(({ name }) => names.test(name)).map(({ pid }) => pid));
  for (let before = -1; before !== found.size; ) {
    before = found.size;
    for (const { pid, parent } of all) if (found.has(parent)) found.add(pid);
  }
  return found;
}

const text = (selector) => [...document.querySelectorAll(selector)].map((one) => one.textContent).join("\n").trim();
const has = (selector, text) => {
  const box = document.querySelector(selector);
  return (box?.value ?? box?.textContent ?? "").includes(text);
};
const isEmpty = (selector) => {
  const box = document.querySelector(selector);
  return box !== null && box.getBoundingClientRect().width > 0 && (box.value ?? box.textContent).replace("❯", "").trim() === "";
};
/** When the old chat's `text` was gone and an empty message box there, both in one frame. */
const newAt = (says, text, selector, ms) =>
  new Promise((done) => {
    const end = performance.now() + ms;
    const look = () => {
      const box = document.querySelector(selector);
      const isOld = [...document.querySelectorAll(says)].some((one) => one.getBoundingClientRect().height > 0 && one.textContent.includes(text));
      if (!isOld && box && box.getBoundingClientRect().width > 0 && (box.value ?? box.textContent).replace("❯", "").trim() === "") {
        const channel = new MessageChannel();
        channel.port1.onmessage = () => done(performance.timeOrigin + performance.now());
        channel.port2.postMessage(0);
      } else if (performance.now() > end) done(null);
      else requestAnimationFrame(look);
    };
    look();
  });

export { isEmpty, under };
