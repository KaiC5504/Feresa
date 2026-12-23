// The Electron trial (#86): Feresa's interface in Electron beside today's Tauri window, on the same
// core, in scratch folders, with the fake claude.
//
//   node tools/electron-trial.mjs build      builds both into target/trial
//   node tools/electron-trial.mjs check      a chat, a terminal and pages in Electron, off the screen
//   node tools/electron-trial.mjs measure    start time, typing delay, memory and size of both, off the screen
//   node tools/electron-trial.mjs open electron|tauri    opens one to try by hand
//
// It only ever stops processes it started, by pid.

import { spawn, spawnSync } from "node:child_process";
import { copyFileSync, cpSync, existsSync, mkdirSync, readdirSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { chromium, Core, freePort, processesNaming, ps, refuseBesideFeresaDev, repo, sleep, until } from "./e2e-lib.mjs";

const desktop = join(repo, "apps", "desktop");
const target = join(repo, "target", "trial");
const release = join(target, "release");
const packed = join(target, "electron");
const APPS = {
  tauri: { exe: join(release, "feresa.exe"), page: "http://tauri.localhost" },
  electron: { exe: join(packed, "Feresa Trial.exe"), page: "feresa://app" },
};
const PROGRAMS = ["feresa-core.exe", "feresa-helper.exe", "feresa-fake-claude.exe"];

const median = (list) => [...list].sort((a, b) => a - b)[Math.floor(list.length / 2)];
const round = (n) => Math.round(n * 10) / 10;
const fail = (why) => {
  throw new Error(why);
};

function run(line, cwd, env = {}) {
  if (spawnSync(line, { cwd, shell: true, stdio: "inherit", env: { ...process.env, ...env } }).status !== 0) fail(`${line} failed`);
}

function build() {
  // Optimised, but a dev build by name, so that neither window ever meets the owner's own Feresa.
  const env = { CARGO_TARGET_DIR: target, CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS: "true" };
  run("cargo build --release --locked -p feresa-core -p feresa-helper -p feresa-agents --bin feresa-core --bin feresa-helper --bin feresa-fake-claude", repo, env);
  run("npm run tauri build -- --no-bundle", desktop, env);
  pack();
}

function pack() {
  run("npx vite build", desktop);
  run("npx vite build -c vite.electron.config.ts", desktop);
  rmSync(packed, { recursive: true, force: true });
  cpSync(join(desktop, "node_modules", "electron", "dist"), packed, { recursive: true });
  renameSync(join(packed, "electron.exe"), APPS.electron.exe);
  rmSync(join(packed, "resources", "default_app.asar"), { force: true });
  for (const file of readdirSync(join(packed, "locales"))) if (file !== "en-US.pak") rmSync(join(packed, "locales", file));
  const app = join(packed, "resources", "app");
  cpSync(join(desktop, "dist-electron"), app, { recursive: true });
  cpSync(join(desktop, "dist"), join(app, "page"), { recursive: true });
  writeFileSync(join(app, "package.json"), JSON.stringify({ name: "feresa-trial", version: "0.1.0", main: "main.cjs" }));
  for (const name of PROGRAMS) copyFileSync(join(release, name), join(packed, name));
}

/** The processes under `pid`, itself first. */
function tree(pid) {
  const all = ps('Get-CimInstance Win32_Process | ForEach-Object { "$($_.ProcessId)|$($_.ParentProcessId)|$($_.Name)|$(([DateTimeOffset]$_.CreationDate).ToUnixTimeMilliseconds())" }')
    .split(/\r?\n/)
    .map((row) => row.split("|"))
    .map(([id, parent, name, began]) => ({ pid: Number(id), parent: Number(parent), name, began: Number(began) }));
  const found = all.filter((one) => one.pid === pid);
  // Windows gives an ended parent's pid to another program, whose children are then younger than it.
  for (const one of found) found.push(...all.filter((other) => other.parent === one.pid && other.pid !== one.pid && other.began >= one.began));
  return found;
}

class App {
  constructor(kind, root) {
    this.kind = kind;
    this.layout = { dataDir: join(root, "data") };
    this.root = root;
    this.project = join(root, "Atlas");
    if (existsSync(this.project)) return;
    mkdirSync(this.project, { recursive: true });
    writeFileSync(join(this.project, "readme.md"), "# Atlas\n");
    for (const args of [["init", "-q", "-b", "main"], ["add", "."], ["-c", "user.name=Trial", "-c", "user.email=trial@example.com", "commit", "-qm", "First"]])
      if (spawnSync("git", args, { cwd: this.project }).status !== 0) fail(`git ${args[0]} failed`);
  }

  spawn(env = {}, args = []) {
    this.began = Date.now();
    this.window = spawn(APPS[this.kind].exe, args, {
      env: {
        ...process.env,
        FERESA_DATA_DIR: this.layout.dataDir,
        FERESA_BACKUP_DIR: join(this.root, "backups"),
        FERESA_CLAUDE_EXE: join(release, "feresa-fake-claude.exe"),
        FERESA_LINK_LOOPBACK: "1",
        FERESA_PHONE_NET: "off",
        FAKE_CLAUDE_INTERVAL_MS: "20",
        ...env,
      },
      stdio: "ignore",
      detached: true,
    });
  }

  async start() {
    const port = await freePort();
    const flags = [`--remote-debugging-port=${port}`, "--mute-audio", "--disable-features=CalculateNativeWinOcclusion"];
    this.spawn(
      { FERESA_NO_FOCUS: "1", FERESA_OFF_SCREEN: "1", WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: flags.join(" ") },
      this.kind === "electron" ? flags : [],
    );
    this.browser = await until("the debugging port", 30_000, () => chromium.connectOverCDP(`http://127.0.0.1:${port}`), 50);
    this.page = await until("the interface", 30_000, async () =>
      this.browser.contexts().flatMap((context) => context.pages()).find((page) => page.url().startsWith(APPS[this.kind].page)),
    );
    this.page.setDefaultTimeout(10_000);
    await this.page.locator(".sidebar-top").waitFor();
  }

  /** From the start of the program to the first content drawn, and to the largest. */
  async startTimes() {
    await sleep(1_500);
    const drawn = await this.page.evaluate(async () => {
      const largest = await new Promise((done) => {
        new PerformanceObserver((list) => done(list.getEntries().at(-1).startTime)).observe({ type: "largest-contentful-paint", buffered: true });
        setTimeout(() => done(Number.NaN), 1_000);
      });
      const first = performance.getEntriesByType("paint").find(({ name }) => name === "first-contentful-paint")?.startTime;
      return { origin: performance.timeOrigin, first, largest };
    });
    return { first: drawn.origin + drawn.first - this.began, largest: drawn.origin + drawn.largest - this.began };
  }

  async addProject() {
    const core = await until("the core", 15_000, () => Core.open(this.layout));
    const known = await core.request("project.list", {});
    if (known.length === 0) await core.request("project.add", { path: this.project });
    core.close();
  }

  async newSession() {
    await this.page.getByRole("button", { name: /^New session in / }).first().click();
    await this.page.getByRole("textbox", { name: "Message" }).waitFor();
  }

  async say(text) {
    await this.page.getByRole("button", { name: "Stop", exact: true }).waitFor({ state: "hidden" });
    await this.page.getByRole("textbox", { name: "Message" }).fill(text);
    await this.page.getByRole("button", { name: "Send" }).click();
  }

  async newTab(what) {
    await this.page.getByRole("button", { name: "New tab", exact: true }).click();
    await this.page.getByRole("menuitem", { name: what }).click();
  }

  async visit(address, title) {
    await this.newTab("Browser page");
    const box = this.page.getByRole("combobox", { name: "Address" });
    await box.fill(address);
    await box.press("Enter");
    await this.page.getByRole("tab", { name: title, selected: true }).waitFor({ timeout: 15_000 });
  }

  /** What the window alone uses: not the core, nor what runs under it. */
  memory() {
    const all = tree(this.window.pid);
    const not = new Set();
    for (const { pid, parent, name } of all) if (name.startsWith("feresa-") || not.has(parent)) not.add(pid);
    const mine = all.filter(({ pid }) => !not.has(pid));
    const own = ps(
      `Get-CimInstance Win32_PerfFormattedData_PerfProc_Process | Where-Object { $_.IDProcess -in ${mine.map(({ pid }) => pid).join(",")} } | ForEach-Object { $_.WorkingSetPrivate }`,
    );
    return { programs: [...new Set(mine.map(({ name }) => name))].join(", "), processes: mine.length, mb: Math.round(own.split(/\s+/).reduce((sum, bytes) => sum + Number(bytes), 0) / 1024 / 1024) };
  }

  async closeWindow() {
    await this.browser?.close().catch(() => {});
    for (const { pid, name } of tree(this.window.pid)) if (!name.startsWith("feresa-")) spawnSync("taskkill", ["/PID", String(pid), "/F"]);
    await sleep(700);
  }

  /** A helper starts a vanished core again, so this goes round until nothing names this run's own folder. */
  async stop() {
    if (this.window) await this.closeWindow();
    for (let round = 0; round < 10; round++) {
      const left = processesNaming(basename(this.root)).filter(({ name }) => name.startsWith("feresa-"));
      if (left.length === 0) return;
      for (const { pid } of left.flatMap(({ pid }) => tree(pid))) spawnSync("taskkill", ["/PID", String(pid), "/F"]);
      await sleep(400);
    }
    fail(`something still runs from ${this.root}`);
  }
}

async function withApp(kind, work) {
  const root = join(tmpdir(), `feresa-trial-${kind}-${process.pid}-${Date.now()}`);
  const app = new App(kind, root);
  try {
    return await work(app);
  } catch (error) {
    await app.page?.screenshot({ path: join(target, `failed-${kind}.png`) }).catch(() => {});
    throw error;
  } finally {
    await app.stop();
    try {
      rmSync(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 });
    } catch (error) {
      console.error(`could not remove ${root}: ${error.message}`);
    }
  }
}

/** A page on this computer: what is clicked in it is told back here. */
async function serve() {
  const clicks = [];
  const server = createServer((request, response) => {
    if (request.url.startsWith("/clicked")) clicks.push(request.url);
    response.writeHead(200, { "content-type": "text/html" });
    response.end(`<!doctype html><title>Kites</title><body style="margin:0;background:rgb(10,200,30);font:20px sans-serif">
      <h1>Kites</h1><button onclick="this.textContent='Pressed'; fetch('/clicked')">Press</button><input aria-label="Name">
      <p id=node></p><script>node.textContent = 'node: ' + (typeof require) + ' shell: ' + (typeof feresaShell)</script>`);
  });
  const port = await freePort();
  await new Promise((done) => server.listen(port, "127.0.0.1", done));
  return { address: `http://127.0.0.1:${port}/`, clicks, close: () => server.close() };
}

async function check() {
  const web = await serve();
  const says = (text) => console.log(`ok  ${text}`);
  try {
    await withApp("electron", async (app) => {
      await app.start();
      await app.addProject();
      await app.newSession();
      await app.say("count to 20 slowly");
      const chat = app.page.locator(".chat-row");
      // It asks this once it has counted.
      await app.page.getByRole("button", { name: "Allow once" }).waitFor();
      if (!(await chat.allInnerTexts()).join("\n").match(/19\s+20/)) fail("the count is not in the chat");
      await app.page.getByRole("button", { name: "Stop", exact: true }).click();
      says("a chat streams its answer");

      const tools = [
        `use browser_open ${JSON.stringify({ url: web.address })}`,
        "use browser_read {}",
        'use browser_act {"action":"click","at":"e1"}',
        'use browser_act {"action":"type","at":"e2","text":"Ada"}',
        "use browser_screenshot {}",
        'use browser_script {"script":"return document.title + 1"}',
      ];
      await app.say(tools.join("\n"));
      await until("Claude's click", 30_000, async () => web.clicks.length === 1);
      says("Claude opened a page and clicked in it");
      const core = await Core.open(app.layout);
      const [{ id: project_id }] = await core.request("project.list", {});
      const [{ id: session_id }] = await core.request("session.list", { project_id });
      const [{ id: thread_id }] = await core.request("thread.list", { session_id });
      await until("the script's answer", 30_000, async () => (await chat.allInnerTexts()).join("\n").includes("Kites1"));
      const told = JSON.stringify(await core.request("thread.open", { thread_id }), null, 1);
      writeFileSync(join(target, "claude.txt"), told);
      for (const part of ["Clicked button", "Typed into", "node: undefined shell: undefined", "The picture is"]) if (!told.includes(part)) fail(`Claude was not told "${part}": see target/trial/claude.txt`);
      says("Claude read it, typed in it, took a picture of it and ran a script; the page has no Node and no shell");

      await app.visit(web.address, "Kites");
      await app.page.locator(".web-page.is-front").waitFor();
      await sleep(500);
      await app.page.screenshot({ path: join(target, "page.png") });
      await app.page.getByRole("button", { name: "Browser menu" }).click();
      await app.page.getByRole("menu", { name: "Browser menu" }).waitFor();
      await sleep(400);
      await app.page.screenshot({ path: join(target, "menu.png") });
      await app.page.keyboard.press("Escape");
      says("the owner's own page tab opens, with the menu over it");
      const engine = await app.page.evaluate(() => navigator.userAgentData.brands.map(({ brand, version }) => `${brand} ${version}`).join(", "));
      const programs = [...new Set(tree(app.window.pid).map(({ name }) => name))];
      if (programs.some((name) => /edge/i.test(name))) fail(`Edge runs under it: ${programs}`);
      says(`the window and its pages run on ${engine}, in ${programs.join(", ")}`);

      await app.newTab("Terminal");
      await app.page.locator(".xterm-helper-textarea").last().waitFor({ state: "attached" });
      await sleep(2_500);
      await app.page.keyboard.type("echo kite-$(40+2)");
      await app.page.keyboard.press("Enter");
      await until("the terminal's answer", 15_000, async () => {
        const [terminal] = await core.request("terminal.list", { session_id });
        const { scrollback } = await core.request("terminal.attach", { terminal_id: terminal.id });
        const text = typeof scrollback === "string" ? scrollback : JSON.stringify(scrollback);
        return text.includes("kite-42") || Buffer.from(text, "base64").toString().includes("kite-42");
      });
      core.close();
      await app.page.screenshot({ path: join(target, "terminal.png") });
      says("a terminal runs a command");
    });
  } finally {
    web.close();
  }
}

/** Milliseconds from each key to the frame that shows it: by the page's own clock, and as the browser reports it. */
async function typing(app) {
  const box = app.page.getByRole("textbox", { name: "Message" });
  await box.fill("");
  await box.focus();
  await app.page.evaluate(() => {
    const lags = [];
    const events = [];
    const box = document.querySelector(".composer-input");
    let at;
    box.addEventListener("keydown", (event) => (at = event.timeStamp), { capture: true });
    box.addEventListener("input", () => {
      const pressed = at;
      requestAnimationFrame(() => {
        const channel = new MessageChannel();
        channel.port1.onmessage = () => lags.push(performance.now() - pressed);
        channel.port2.postMessage(0);
      });
    });
    new PerformanceObserver((list) => {
      for (const { name, duration } of list.getEntries()) if (name === "keydown") events.push(duration);
    }).observe({ type: "event", durationThreshold: 16 });
    window.trial = { lags, events };
  });
  const text = "The quick brown fox jumps over the lazy dog and then it goes home to sleep for a long time.";
  await app.page.keyboard.type(text, { delay: 35 });
  await sleep(500);
  const { lags, events } = await app.page.evaluate(() => window.trial);
  if (lags.length !== text.length) fail(`${lags.length} of ${text.length} keys were timed`);
  return { keys: lags.length, median: round(median(lags)), worst: round(Math.max(...lags)), presented: events.length ? median(events) : "under 16" };
}

function sizeOf(folder) {
  let bytes = 0;
  for (const entry of readdirSync(folder, { recursive: true, withFileTypes: true }))
    if (entry.isFile() && !PROGRAMS.includes(entry.name)) bytes += statSync(join(entry.parentPath, entry.name)).size;
  return Math.round(bytes / 1024 / 1024);
}

async function measure(runs = 3) {
  refuseBesideFeresaDev();
  const web = await serve();
  const result = {};
  try {
    for (const kind of ["tauri", "electron", "tauri", "electron"]) {
      await withApp(kind, async (app) => {
        const into = (result[kind] ??= { cold: [], again: [], rounds: [] });
        await app.start();
        await app.addProject();
        await app.stop();
        for (let i = 0; i < runs; i++) {
          await app.start();
          into.cold.push(await app.startTimes());
          await app.closeWindow();
          await app.start();
          into.again.push(await app.startTimes());
          if (i < runs - 1) await app.stop();
        }
        await app.newSession();
        await sleep(8_000);
        const rest = app.memory();
        await app.say("say hello");
        await app.page.locator(".chat-row").filter({ hasText: "hello" }).last().waitFor({ timeout: 20_000 });
        // The first message turns the start page into a chat, with a message box of its own.
        await app.page.getByRole("button", { name: "Stop", exact: true }).waitFor({ state: "hidden" });
        await sleep(1_500);
        const idle = await typing(app);
        await app.page.getByRole("textbox", { name: "Message" }).fill("");
        await app.say("count to 900 slowly");
        await sleep(1_500);
        const streaming = await typing(app);
        await app.visit(web.address, "Kites");
        await sleep(8_000);
        const round = { rest, idle, streaming, withPage: app.memory(), hz: await rate(app) };
        into.rounds.push(round);
        console.log(kind, JSON.stringify(round));
      });
    }
  } finally {
    web.close();
  }
  const table = Object.entries(result).map(([kind, { cold, again, rounds }]) => ({
    app: kind,
    "cold start ms": Math.round(median(cold.map(({ first }) => first))),
    "cold, all drawn": Math.round(median(cold.map(({ largest }) => largest))),
    "start again ms": Math.round(median(again.map(({ first }) => first))),
    "again, all drawn": Math.round(median(again.map(({ largest }) => largest))),
  }));
  console.table(table);
  console.log(`size, without the core and helper: tauri ${Math.round(statSync(APPS.tauri.exe).size / 1024 / 1024)} MB, electron ${sizeOf(packed)} MB`);
  writeFileSync(join(target, "measured.json"), JSON.stringify(result, null, 2));
}

const rate = (app) =>
  app.page.evaluate(
    () =>
      new Promise((done) => {
        let frames = 0;
        const began = performance.now();
        requestAnimationFrame(function next(now) {
          frames++;
          if (now - began < 1_000) requestAnimationFrame(next);
          else done(Math.round((frames * 1_000) / (now - began)));
        });
      }),
  );

/** For the owner's hands: on the screen, in a folder that stays between runs. */
async function openByHand(kind) {
  if (!(kind in APPS)) fail("say which: electron or tauri");
  if (kind === "tauri") refuseBesideFeresaDev();
  const app = new App(kind, join(tmpdir(), `feresa-trial-by-hand-${kind}`));
  app.spawn();
  await app.addProject();
  app.window.unref();
  console.log(`${kind} is open. Its answers come from the fake claude: try "count to 900 slowly" and type meanwhile.`);
}

const [what, which] = process.argv.slice(2);
const work = { build, pack, check, measure: () => measure(which === undefined ? undefined : Number(which)), open: () => openByHand(which) }[what];
if (work === undefined) fail("say build, check, measure or open");
await work();
process.exit(0);
