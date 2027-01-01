// What the end-to-end checks share: the scratch layout, building and installing Feresa Dev,
// staging an update, reaching the app's page, and the cleanup that stops only what a run started.

import { execFileSync, spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { appendFileSync, closeSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, openSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { nameOf, placeWindow } from "./electron/place.mjs";

export const repo = resolve(import.meta.dirname, "..");
const require = createRequire(join(repo, "apps/desktop/package.json"));
export const { chromium } = require("playwright-core");

export const DESKTOP = "feresa.exe";
export const CORE = "feresa-core.exe";
export const HELPER = "feresa-helper.exe";
/** Where tools/update.ps1 -Dev builds. */
export const BUILT = join(repo, "target", "next", "debug");
export const FAKE = join(BUILT, "feresa-fake-claude.exe");
const PROTOCOL = Number(
  readFileSync(join(repo, "crates/protocol/src/lib.rs"), "utf8").match(/PROTOCOL_VERSION: u32 = (\d+)/)[1],
);

/** Without a console window, which would come to the front of whatever is looked at. */
export function ps(script) {
  return execFileSync("pwsh", ["-NoProfile", "-Command", script], { encoding: "utf8", windowsHide: true }).trim();
}

/** What a script says that only reads: on a busy PC Windows now and then fails to list its processes. */
export function listing(script) {
  for (let left = 2; ; left--) {
    try {
      return ps(script);
    } catch (error) {
      if (left === 0) throw error;
    }
  }
}

function rows(filter) {
  const out = listing(
    `Get-CimInstance Win32_Process -Filter "${filter}" | ForEach-Object { "$($_.ProcessId)|$($_.ParentProcessId)|$($_.ExecutablePath)|$(([DateTimeOffset]$_.CreationDate).ToUnixTimeMilliseconds())|$($_.Name)" }`,
  );
  return out
    .split(/\r?\n/)
    .filter(Boolean)
    .map((row) => {
      const [pid, parent, path, created, name] = row.split("|");
      return { pid: Number(pid), parent: Number(parent), path: path ?? "", created: Number(created), name };
    });
}

/** Running processes by image name, with the path each runs from and when each started. */
export const processes = (image) => rows(`Name='${image}'`);

/** The processes `pid` started that still run. */
export const childrenOf = (pid) => rows(`ParentProcessId=${pid}`);

/** The processes whose command line names `folder`, which a browser's all do with the one its data is in. */
export function processesNaming(folder) {
  const pattern = folder.replaceAll("\\", "\\\\").replaceAll("_", "[_]").replaceAll("'", "\\'");
  return rows(`CommandLine LIKE '%${pattern}%' AND ProcessId<>$PID`);
}

export const running = (pid) => rows(`ProcessId=${pid}`).length > 0;

/** The processes a run started, each with when it began: Windows gives an ended one's pid to another program. */
class Started {
  #began = new Map();

  add(pid) {
    for (const { created } of rows(`ProcessId=${pid}`)) this.#began.set(pid, created);
  }

  running() {
    return [...this.#began].filter(([pid, began]) => rows(`ProcessId=${pid}`)[0]?.created === began).map(([pid]) => pid);
  }
}

/**
 * How long a wait of `ms` may last here. Checks side by side slow one another down, and a limit is there to tell what never
 * comes from what comes late, so theirs are longer.
 */
export const patient = (ms) => ms * (Number(process.env.FERESA_CHECK_PATIENCE) || 1);

/** Waits for what `attempt` gives, not false. */
export const until = (what, ms, attempt, every) => within(what, patient(ms), attempt, every);

/** The same where the time itself is checked, so that no patience stretches it. */
export async function within(what, ms, attempt, every = 250) {
  const deadline = Date.now() + ms;
  for (;;) {
    const value = await Promise.resolve().then(attempt).catch(() => undefined);
    if (value !== undefined && value !== false) return value;
    if (Date.now() > deadline) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, every));
  }
}

/**
 * What a page answers, or `fallback` when its window went meanwhile: the core holds that window's
 * sockets too, so a question to a page that is gone would wait for ever.
 */
export const answered = (question, fallback) => Promise.race([question.catch(() => fallback), sleep(2_000).then(() => fallback)]);

/** Lets go of a page, without waiting: a window that is gone never says it closed. */
export const leave = (browser) => void browser?.close().catch(() => {});

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

export function freePort() {
  return new Promise((done, fail) => {
    const server = createServer();
    server.once("error", fail);
    server.listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      server.close(() => done(port));
    });
  });
}

export function stamp(path) {
  const bytes = readFileSync(path);
  return { size: bytes.length, sha256: createHash("sha256").update(bytes).digest("hex") };
}

/** Scratch install, data and backup folders under %TEMP%, and the pids this run started. */
export function scratchLayout(prefix) {
  const scratch = mkdtempSync(join(tmpdir(), prefix));
  const dataDir = join(scratch, "data");
  return {
    scratch,
    install: join(scratch, "install"),
    dataDir,
    backupDir: join(scratch, "backups"),
    updateDir: join(dataDir, "update"),
    started: new Started(),
  };
}

/** What a debug build holds while it runs, named after its identifier (`toast::app_id`); a release has another. */
const DEV_LOCK = "dev.feresa.desktop-sim";

export const feresaDevRuns = () =>
  ps(`$lock = $null; [Threading.Mutex]::TryOpenExisting('${DEV_LOCK}', [ref]$lock)`) === "True";

/** Refuses to run beside another Feresa Dev, which a new window would hand itself over to. */
export function refuseBesideFeresaDev() {
  if (!feresaDevRuns()) return;
  const open = processes(DESKTOP).map((p) => `${p.pid} ${p.path}`);
  throw new Error(`close the running Feresa Dev first; the windows open now: ${open.join(", ")}`);
}

/** Builds the debug app into target\next with tools/update.ps1 -Dev; returns the folder it staged it in. */
export function buildDev(layout) {
  const build = spawnSync("pwsh", ["-NoProfile", "-File", join(repo, "tools/update.ps1"), "-Dev", "-DataDir", join(layout.scratch, "build")], {
    stdio: "inherit",
  });
  if (build.status !== 0) throw new Error("tools/update.ps1 -Dev failed");
  return join(layout.scratch, "build", "update");
}

export function buildFakeClaude() {
  const args = ["build", "-p", "feresa-agents", "--bin", "feresa-fake-claude", "--target-dir", join(repo, "target", "next")];
  if (spawnSync("cargo", args, { stdio: "inherit", cwd: repo }).status !== 0) throw new Error("building the fake claude failed");
}

/** Copies the built programs from `built` into the scratch install folder, and their window beside the data; `helper: false` leaves the helper out. */
export function installDev(layout, from, { helper = true } = {}) {
  const windows = join(from, "..", "window");
  // Beside a staged build there is one folder for each window; beside target\next's programs, the last one packed.
  if (existsSync(join(windows, DESKTOP))) placeWindow(windows, nameOf(windows), layout.dataDir);
  else for (const name of readdirSync(windows)) placeWindow(join(windows, name), name, layout.dataDir);
  mkdirSync(layout.install, { recursive: true });
  for (const name of [DESKTOP, CORE, HELPER]) {
    const built = join(from, name);
    if (name !== HELPER || (helper && existsSync(built))) copyFileSync(built, join(layout.install, name));
  }
}

export const coreFile = (layout) => JSON.parse(readFileSync(join(layout.dataDir, "core.json"), "utf8"));
export const helperFile = (layout) => JSON.parse(readFileSync(join(layout.dataDir, "helper.json"), "utf8"));

export const helperInstalled = (layout) => existsSync(join(layout.install, HELPER));

/**
 * Processes started from the install folder's `file`. Windows names a process, and gives its
 * path, after the file it started from, even once an update renamed that file to `.old.exe`.
 */
export const runsFromInstall = (layout, file) =>
  processes(file).filter((p) => p.path.toLowerCase() === join(layout.install, file).toLowerCase());

/**
 * Stages the installed programs, each changed by bytes added at its end, which Windows ignores.
 * `helperProtocol` overrides the range the core's version line gives, and `window` names the build of the window.
 */
export function stage(layout, { desktop, core, helper = false, helperProtocol, window }) {
  const { install, updateDir } = layout;
  mkdirSync(updateDir, { recursive: true });
  rmSync(join(updateDir, "manifest.json"), { force: true });
  const programs = [
    [DESKTOP, desktop],
    [CORE, core],
  ];
  if (helperInstalled(layout)) programs.push([HELPER, helper]);
  for (const [name, change] of programs) {
    copyFileSync(join(install, name), join(updateDir, name));
    if (change) appendFileSync(join(updateDir, name), `feresa update e2e ${Date.now()} ${Math.random()}`);
  }
  const version = execFileSync(join(install, CORE), ["--version"], { encoding: "utf8" });
  const [, app_version, protocol, schema, helperMin, helperMax] = version.match(
    /^feresa-core (\S+) \(protocol (\d+), schema (\d+)(?:, helper-protocol (\d+)-(\d+))?\)/,
  );
  const manifest = {
    app_version,
    protocol_version: Number(protocol),
    schema_version: Number(schema),
    built_ms: Date.now(),
    desktop: stamp(join(updateDir, DESKTOP)),
    core: stamp(join(updateDir, CORE)),
  };
  if (window !== undefined) manifest.window = window;
  if (helperInstalled(layout)) manifest.helper = stamp(join(updateDir, HELPER));
  if (helperProtocol !== undefined) manifest.helper_protocol = helperProtocol;
  else if (helperMin !== undefined) manifest.helper_protocol = [Number(helperMin), Number(helperMax)];
  writeFileSync(join(updateDir, "manifest.json"), JSON.stringify(manifest));
  return manifest;
}

/** A connection to the core as a native client: requests, and the events it is sent. */
export class Core {
  static async open(layout) {
    const { port, token } = coreFile(layout);
    const core = new Core(new WebSocket(`ws://127.0.0.1:${port}`, ["feresa.v1", `feresa.token.${token}`]));
    await new Promise((done, failed) => {
      core.ws.addEventListener("open", done, { once: true });
      core.ws.addEventListener("error", () => failed(new Error("the core refused the connection")), { once: true });
    });
    await core.request("hello", { protocol_version: PROTOCOL, client: "e2e" });
    return core;
  }

  constructor(ws) {
    this.ws = ws;
    this.next = 1;
    this.pending = new Map();
    this.handlers = new Map();
    ws.addEventListener("message", (event) => {
      const frame = JSON.parse(String(event.data));
      if ("event" in frame) {
        for (const handler of this.handlers.get(frame.event) ?? []) handler(frame.data);
        return;
      }
      const waiting = this.pending.get(frame.id);
      this.pending.delete(frame.id);
      if ("error" in frame) waiting?.failed(new Error(`${frame.error.code}: ${frame.error.message}`));
      else waiting?.done(frame.result);
    });
    ws.addEventListener("close", () => {
      for (const waiting of this.pending.values()) waiting.failed(new Error("the connection to the core closed"));
      this.pending.clear();
    });
  }

  request(method, params) {
    const id = this.next++;
    return new Promise((done, failed) => {
      this.pending.set(id, { done, failed });
      this.ws.send(JSON.stringify({ id, method, params }));
    });
  }

  on(event, handler) {
    if (!this.handlers.has(event)) this.handlers.set(event, new Set());
    this.handlers.get(event).add(handler);
  }

  close() {
    this.ws.close();
  }
}

/** Pairs two cores of this PC, each as `{ name, core }` with the name it goes by, and gives each its `other`. */
export async function pair(pc, laptop) {
  const ask = (device, method, params = {}) => device.core.request(method, params);
  const fail = (why) => {
    throw new Error(why);
  };
  for (const device of [pc, laptop]) await ask(device, "device.pair_start");
  const { addresses } = await ask(laptop, "device.list");
  if (addresses.some((it) => !it.startsWith("127.0.0.1:"))) fail(`the laptop is on ${addresses.join(", ")}`);
  await ask(pc, "device.pair_address", { address: addresses[0] });
  const digits = [];
  for (const device of [pc, laptop]) {
    const shown = async () => (await ask(device, "device.list")).pairing?.confirm?.digits;
    digits.push(await until(`${device.name}'s digits`, 10_000, shown, 100));
  }
  if (!/^\d{6}$/.test(digits[0]) || digits[0] !== digits[1]) fail(`the digits are ${digits.join(" and ")}`);
  for (const device of [pc, laptop]) await ask(device, "device.pair_confirm", { same: true });
  for (const device of [pc, laptop]) {
    const online = async () => (await ask(device, "device.list")).devices.find((it) => it.online);
    device.other = await until(`${device.name} to be connected`, 10_000, online, 100);
  }
  if (pc.other.name !== laptop.name || laptop.other.name !== pc.name) fail("a device has the wrong name");
}

/** The window's own process, once `launch` or an update started it: Chromium's others began after it. */
export const windowOf = ({ dataDir }) =>
  processes(DESKTOP)
    .filter(({ path }) => path.toLowerCase().startsWith(join(dataDir, "window").toLowerCase()))
    .sort((one, other) => one.created - other.created)[0];

/** Starts the installed `feresa.exe` on the scratch folders; what it says goes to `window.log`. */
export function start(layout, env = {}) {
  const said = openSync(join(layout.scratch, "window.log"), "a");
  const app = spawn(join(layout.install, DESKTOP), [], {
    env: {
      ...process.env,
      FERESA_DATA_DIR: layout.dataDir,
      FERESA_BACKUP_DIR: layout.backupDir,
      FERESA_NO_FOCUS: "1",
      FERESA_OFF_SCREEN: "1",
      // Any free one, which Chromium writes down: the core holds on to the port of the window that started it.
      FERESA_DEBUG_PORT: "0",
      ...env,
    },
    stdio: ["ignore", "ignore", said],
    detached: true,
  });
  closeSync(said);
  layout.started.add(app.pid);
  return app;
}

/** Starts Feresa and gives its window's process. */
export async function launch(layout, env = {}) {
  start(layout, env);
  const window = await until("the window", 30_000, async () => windowOf(layout));
  layout.started.add(window.pid);
  return window;
}

/** The debugging port of the window that began last, after `since`, which it writes into either folder (`electron/folders.ts`). */
export function portOfWindow(dataDir, since) {
  const [last] = ["electron", "electron-2"]
    .map((folder) => join(dataDir, folder, "DevToolsActivePort"))
    .filter((file) => existsSync(file) && statSync(file).mtimeMs >= since)
    .sort((one, other) => statSync(other).mtimeMs - statSync(one).mtimeMs);
  return last === undefined ? undefined : Number(readFileSync(last, "utf8").split("\n")[0]);
}

/** The app's page once it shows `ready`, which an empty data folder shows once the lists came back; `null` waits for nothing. `since` is a time before the window began, when it is known. */
export async function attach(layout, ready = "Add a project to start", since = undefined) {
  const browser = await until("the page's debugging port", 60_000, async () => {
    // The port of a window that is gone can still take a connection, and never answers.
    const port = portOfWindow(layout.dataDir, since ?? windowOf(layout).created);
    if (port === undefined) return undefined;
    const at = `http://127.0.0.1:${port}`;
    const answer = await fetch(`${at}/json/version`, { signal: AbortSignal.timeout(1_000) });
    return answer.ok ? chromium.connectOverCDP(at) : undefined;
  }, 50);
  const page = await until("the app's page", 30_000, async () =>
    browser
      .contexts()
      .flatMap((c) => c.pages())
      .find((p) => p.url() === "feresa://app/"),
  50);
  if (ready !== null) await page.getByText(ready).first().waitFor({ timeout: patient(60_000) });
  return { browser, page };
}

/** Waits for the shell's minute check to see the staged build, then clicks Update; returns when it clicked. */
export async function clickUpdate(page) {
  await page.getByRole("status").getByRole("button", { name: "Update", exact: true }).waitFor({ timeout: patient(90_000) });
  const at = Date.now();
  await page.getByRole("status").getByRole("button", { name: "Update" }).click();
  return at;
}

/** An update that goes in by itself waits from here on, as with a menu of the owner's open, until `letUpdateIn`. */
export const holdUpdate = (page) =>
  page.evaluate(() => {
    const menu = Object.assign(document.createElement("div"), { id: "holds-update" });
    menu.setAttribute("role", "menu");
    document.body.append(menu);
  });

/** Waits for the shell's minute check to see the staged build, runs `before`, and lets it in; returns when. */
export async function letUpdateIn(page, before = async () => {}) {
  await until("the staged build", 90_000, () => page.evaluate(async () => (await feresaShell.invoke("update_status")) !== null));
  await before();
  const at = Date.now();
  await page.evaluate(() => document.getElementById("holds-update").remove());
  return at;
}

/**
 * Stops whatever this run started and removes the scratch folders. Whatever runs from the scratch
 * install folder was started by this run. A helper starts a vanished core again, and a core that
 * was starting may start a helper, so this goes round until nothing runs from there.
 */
export async function cleanUp(layout) {
  const kill = (pid) => spawnSync("taskkill", ["/PID", String(pid), "/F"]);
  // An update that is cut short starts the window from before, so one empty look is not the end.
  for (let round = 0, empty = 0; round < 20 && empty < 3; round++) {
    const left = [HELPER, DESKTOP, CORE].flatMap((file) => processes(file).filter(({ path }) => path.startsWith(layout.scratch)));
    empty = left.length === 0 ? empty + 1 : 0;
    for (const { pid } of left) kill(pid);
    await sleep(500);
  }
  for (const pid of layout.started.running()) kill(pid);
  await sleep(1000);
  try {
    rmSync(layout.scratch, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
  } catch (error) {
    console.error(`could not remove ${layout.scratch}: ${error.message}`);
  }
}