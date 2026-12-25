// Feresa's Electron window for the checks: packing it, and driving one in scratch folders with the
// fake claude. It only ever stops processes it started, by pid.

import { spawn, spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { chromium, Core, freePort, processesNaming, ps, repo, sleep, until } from "../e2e-lib.mjs";
import { packWindow } from "./pack.mjs";

const desktop = join(repo, "apps", "desktop");
export const target = join(repo, "target", "trial");
/** Where the core, the helper and the fake claude are; another checkout's do as well. */
export const release = process.env.FERESA_PROGRAMS || join(target, "release");
export const packed = join(target, "electron");
export const PROGRAMS = ["feresa-core.exe", "feresa-helper.exe", "feresa-fake-claude.exe"];

export const fail = (why) => {
  throw new Error(why);
};

function run(line, cwd, env = {}) {
  if (spawnSync(line, { cwd, shell: true, stdio: "inherit", env: { ...process.env, ...env } }).status !== 0) fail(`${line} failed`);
}

export async function build() {
  // Optimised, but a dev build by name, so that it never meets the owner's own Feresa.
  const env = { CARGO_TARGET_DIR: target, CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS: "true" };
  run("cargo build --release --locked -p feresa-core -p feresa-helper -p feresa-agents --bin feresa-core --bin feresa-helper --bin feresa-fake-claude", repo, env);
  await pack();
}

/** Around the programs of the last `build`, with the interface and the native module as they are now. */
export async function pack() {
  run("cargo build --locked -p feresa-shell-node", repo);
  await packWindow(join(repo, "target", "debug", "feresa_shell_node.dll"), packed, true);
  for (const name of PROGRAMS) copyFileSync(join(release, name), join(packed, name));
}

/** The installed `feresa.exe` of a build, which starts the window placed under `name`; gives a copy of its own. */
export function launcher(name) {
  const made = join(target, `launcher-${process.pid}-${name}.exe`);
  // Checks run side by side, and all build theirs to the same place.
  const turn = join(target, "launcher-turn");
  mkdirSync(target, { recursive: true });
  for (const until = Date.now() + 180_000; ; Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 100)) {
    try {
      mkdirSync(turn);
      break;
    } catch (error) {
      if (error.code !== "EEXIST") throw error;
      if (Date.now() > until) fail(`another check still builds a launcher; if none runs, delete ${turn}`);
    }
  }
  try {
    run("cargo build --locked -p feresa-launcher", repo, { FERESA_WINDOW: name });
    copyFileSync(join(repo, "target", "debug", "feresa-launcher.exe"), made);
  } finally {
    rmSync(turn, { recursive: true, force: true });
  }
  process.once("exit", () => rmSync(made, { force: true }));
  return made;
}

/** The processes under `pid`, itself first. */
export function tree(pid) {
  const all = ps('Get-CimInstance Win32_Process | ForEach-Object { "$($_.ProcessId)|$($_.ParentProcessId)|$($_.Name)|$(([DateTimeOffset]$_.CreationDate).ToUnixTimeMilliseconds())" }')
    .split(/\r?\n/)
    .map((row) => row.split("|"))
    .map(([id, parent, name, began]) => ({ pid: Number(id), parent: Number(parent), name, began: Number(began) }));
  const found = all.filter((one) => one.pid === pid);
  // Windows gives an ended parent's pid to another program, whose children are then younger than it.
  for (const one of found) found.push(...all.filter((other) => other.parent === one.pid && other.pid !== one.pid && other.began >= one.began));
  return found;
}

export class App {
  /** More flags for `start`. */
  flags = [];
  /** Without it Chromium measures no sound either. Whoever turns it off mutes every page. */
  isMute = true;
  /** Counts as covered by other windows, as the owner's own can be. */
  isCovered = false;
  /** Where the window runs from. */
  folder = packed;

  constructor(root) {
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
    this.window = spawn(join(this.folder, "feresa.exe"), args, {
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

  async start(more = []) {
    const port = await freePort();
    const flags = [...this.flags, ...more, `--remote-debugging-port=${port}`, ...(this.isMute ? ["--mute-audio"] : []), ...(this.isCovered ? [] : ["--disable-features=CalculateNativeWinOcclusion"])];
    this.spawn({ FERESA_NO_FOCUS: "1", FERESA_OFF_SCREEN: "1", ...(this.isCovered ? { FERESA_COVERED: "1" } : {}) }, flags);
    this.browser = await until("the debugging port", 30_000, () => chromium.connectOverCDP(`http://127.0.0.1:${port}`), 50);
    this.page = await until("the interface", 30_000, async () =>
      this.browser.contexts().flatMap((context) => context.pages()).find((page) => page.url().startsWith("feresa://app") && !page.url().endsWith("/empty")),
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
    await this.page.getByRole("menuitem", { name: what, exact: true }).click();
  }

  async visit(address, title) {
    await this.newTab("Browser");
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

/** The page of a window that began after `since`. Chromium writes the port it took into its folder. */
export async function electronPage({ dataDir }, since) {
  const file = join(dataDir, "electron", "DevToolsActivePort");
  const portOf = () => Number(readFileSync(file, "utf8").split("\n")[0]);
  const browser = await until("the new window's port", 60_000, () => {
    if (statSync(file).mtimeMs < since) return undefined;
    return chromium.connectOverCDP(`http://127.0.0.1:${portOf()}`);
  });
  const page = await until("the new window's page", 30_000, async () =>
    browser.contexts().flatMap((context) => context.pages()).find((one) => one.url() === "feresa://app/"),
  );
  return { browser, page, port: portOf() };
}

/** Runs `work` with an app in a scratch folder, which is gone afterwards. */
export async function withApp(work) {
  const root = join(tmpdir(), `feresa-trial-${process.pid}-${Date.now()}`);
  const app = new App(root);
  try {
    return await work(app);
  } catch (error) {
    await app.page?.screenshot({ path: join(target, "failed.png") }).catch(() => {});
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
export async function serve() {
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

