// End-to-end check of the agent helper on Feresa Dev, in scratch folders, with the fake claude.
//
//   node tools/helper-e2e.mjs [--gap-runs N] [--only update|crash|speed] [--no-build]
//
// Builds the debug app into target\next (tools/update.ps1 -Dev) and the fake claude beside it,
// then, each time on a fresh scratch install started with FERESA_NO_FOCUS=1:
//   1. a turn counting to 300 streams with its permission card open, and a terminal prints a
//      number every 50 ms;
//   2. a build whose core differs is staged and Update clicked: no dialog may appear, and a
//      message sent in the old window right after the click must arrive exactly once;
//   3. the fake claude, the helper and the shell keep their pids while the core's changes; the
//      chat reads exactly 1 to 300 with no "Starting Claude again"; Allow works after the swap;
//      the background agent runs, then shows done; the terminal's numbers run on unbroken,
//      `echo after` and a resize work; "Updated, nothing was stopped" shows; the numbers on
//      screen (the old window's until it goes, then the new one's) never stand still past
//      GAP_LIMIT_MS;
//   4. the same with the core killed mid-stream instead, the background agent already running;
//   5. a staged core claiming helper protocol [99, 99] asks first, listing what runs, and
//      "Update and restart" restarts;
//   6. Quit through the page's tray command leaves no helper, fake claude or shell after 6 s;
//   7. the helper's private memory at rest, and the first text after a send through the helper
//      against the core running children itself (the helper file removed), over 20 sends.
// It only ever stops processes it started, by pid.

import { spawnSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  attach,
  BUILT,
  buildDev,
  childrenOf,
  cleanUp,
  clickUpdate,
  coreFile,
  freePort,
  helperFile,
  installDev,
  launch,
  ps,
  refuseBesideFeresaDev,
  repo,
  running,
  scratchLayout,
  sleep,
  stage,
  until,
} from "./e2e-lib.mjs";

/** Twice the median of the first five update runs (1,230 to 1,372 ms, median 1,359 ms, debug build, PC 30 to 55 % busy). */
const GAP_LIMIT_MS = 2_700;
const QUIT_LIMIT_MS = 6_000;
const MEMORY_LIMIT = 6 * 1024 * 1024;
const FIRST_WORD_SENDS = 20;
const FIRST_WORD_NOISE_MS = 5;
const COUNT_TO = 300;
const FAKE = join(BUILT, "feresa-fake-claude.exe");
const GAP_MESSAGE = "sent in the gap";
const METHODS = join(repo, "apps", "desktop", "src", "protocol", "methods.ts");
const PROTOCOL_VERSION = Number(readFileSync(METHODS, "utf8").match(/PROTOCOL_VERSION = (\d+);/)[1]);
const LOOP = "for ($i=0;;$i++){ $i; Start-Sleep -m 50 }";

const option = (name) => (process.argv.includes(name) ? process.argv[process.argv.indexOf(name) + 1] : undefined);
const gapRuns = Number(option("--gap-runs")) || 1;
/** `update`, `crash` or `speed` runs that part alone, for working on one. */
const only = option("--only");
const log = (line) => console.log(`[helper-e2e] ${line}`);
const fail = (why) => {
  throw new Error(why);
};
/** Whether `pid` runs, asked without a process listing, for polling. */
const alive = (pid) => {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return error.code === "EPERM";
  }
};
const median = (values) => {
  const sorted = [...values].sort((a, b) => a - b);
  const mid = sorted.length >> 1;
  return sorted.length % 2 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
};

/** A connection to the core as a native client: requests, and the events it is sent. */
class Core {
  static async open(layout) {
    const { port, token } = coreFile(layout);
    const core = new Core(new WebSocket(`ws://127.0.0.1:${port}`, ["feresa.v1", `feresa.token.${token}`]));
    await new Promise((done, failed) => {
      core.ws.addEventListener("open", done, { once: true });
      core.ws.addEventListener("error", () => failed(new Error("the core refused the connection")), { once: true });
    });
    await core.request("hello", { protocol_version: PROTOCOL_VERSION, client: "helper-e2e" });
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

/** The core again after it changed, once its core.json names a running core other than `before`. */
async function reopen(layout, before) {
  const pid = await until("a new core", 60_000, async () => {
    const now = coreFile(layout).pid;
    return now !== before && running(now) ? now : undefined;
  });
  layout.started.add(pid);
  return { pid, core: await until("the new core to answer", 30_000, () => Core.open(layout), 500) };
}

/** A terminal followed through every core it outlives: its whole output so far, from the core's scrollback. */
class Terminal {
  constructor(id) {
    this.id = id;
    this.text = "";
  }

  async follow(core) {
    this.core = core;
    core.on("terminal.output", (data) => {
      if (data.terminal_id === this.id) this.text += data.data;
    });
    const { scrollback } = await core.request("terminal.attach", { terminal_id: this.id });
    this.text = scrollback;
  }

  lines() {
    // eslint-disable-next-line no-control-regex
    const plain = this.text.replace(/\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(\x07|\x1b\\)|\x1b[@-_]/g, "");
    return plain.split(/\r?\n|\r/).map((line) => line.trim());
  }

  numbers() {
    return this.lines()
      .filter((line) => /^\d+$/.test(line))
      .map(Number);
  }

  /**
   * Where the loop's numbers skip one or come twice, if they do. The console may repaint its
   * screen, which moves the cursor and prints the rows it shows again; only that may go back.
   */
  broken() {
    // eslint-disable-next-line no-control-regex
    const segments = this.text.split(/\x1b\[[\d;]*H/);
    let high;
    let previous;
    for (const [s, segment] of segments.entries()) {
      // eslint-disable-next-line no-control-regex
      const plain = segment.replace(/\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(\x07|\x1b\\)|\x1b[@-_]/g, "");
      const numbers = plain
        .split(/\r?\n|\r/)
        .map((line) => line.trim())
        .filter((line) => /^\d+$/.test(line))
        .map(Number);
      for (const [i, n] of numbers.entries()) {
        const repaint = n <= (high ?? -1) && (i === 0 ? s > 0 : n === previous + 1);
        if (high !== undefined && n !== high + 1 && !repaint) {
          const at = this.text.indexOf(segment);
          return { from: previous, to: n, raw: JSON.stringify(this.text.slice(Math.max(0, at - 200), at + 400)) };
        }
        high = Math.max(high ?? n, n);
        previous = n;
      }
    }
    return undefined;
  }

  input(data) {
    return this.core.request("terminal.input", { terminal_id: this.id, data });
  }

  async ran(command, answer) {
    const before = this.lines().length;
    await this.input(`${command}\r`);
    // After a resize the console may print the answer by moving the cursor, not on a line of its own.
    const answered = (line) => line === answer || line.endsWith(`${command}${answer}`);
    await until(`the terminal to answer ${command}`, 15_000, async () => this.lines().slice(before).some(answered)).catch(
      (error) => fail(`${error.message}; it shows ${JSON.stringify(this.lines().slice(before).slice(-8))}`),
    );
  }
}

/** The numbers the chat shows, in order. */
const shownNumbers = (page) =>
  page.evaluate(() =>
    [...document.querySelectorAll(".assistant")]
      .map((e) => e.innerText)
      .join("\n")
      .match(/\d+/g)
      ?.map(Number) ?? [],
  );
const lastShown = async (page) => Math.max(0, ...(await shownNumbers(page)));

async function pageOf(browser) {
  return until("the app's page", 30_000, async () =>
    browser
      .contexts()
      .flatMap((c) => c.pages())
      .find((p) => p.url().startsWith("http://tauri.localhost")),
  );
}

/** The helper, and the fake claude and shell it runs. */
function helperTree(layout) {
  const helper = helperFile(layout).pid;
  const children = childrenOf(helper);
  const claude = children.filter((p) => p.name === "feresa-fake-claude.exe").map((p) => p.pid);
  const shells = children.filter((p) => /^(pwsh|powershell|cmd)\.exe$/i.test(p.name)).map((p) => p.pid);
  return { helper, claude, shells };
}

/** Starts a fresh install with a project, and returns the page, the core connection and the session. */
async function setUp(built, { helper = true, update = false } = {}) {
  const layout = scratchLayout("feresa-helper-e2e-");
  const project = join(layout.scratch, "project");
  mkdirSync(project, { recursive: true });
  installDev(layout, built, { helper });
  const port = await freePort();
  const app = launch(layout, port, {
    FERESA_CLAUDE_EXE: FAKE,
    FAKE_CLAUDE_INTERVAL_MS: "200",
    FAKE_CLAUDE_TASK_MS: "60000",
  });
  const { browser, page } = await attach(port);
  const corePid = coreFile(layout).pid;
  layout.started.add(corePid);
  if (coreFile(layout).helper !== helper) fail(`core.json says helper: ${!helper}`);
  // Staged now, so the shell's minute check has seen it by the time the turn runs.
  if (update) stage(layout, { desktop: false, core: true });
  const core = await Core.open(layout);
  const { id: projectId } = await core.request("project.add", { path: project });
  return { layout, port, browser, page, core, corePid, projectId, window: app.pid };
}

/** Starts the counting turn from the start page, opens a terminal running the loop, and waits for both. */
async function startWork(run) {
  const { page, core, projectId } = run;
  await page.getByRole("button", { name: /^New session in / }).first().click();
  const box = page.getByRole("textbox", { name: "Message" });
  await box.fill(`count to ${COUNT_TO} slowly`);
  await page.getByRole("button", { name: "Send" }).click();
  await page.getByRole("button", { name: "Allow once" }).waitFor({ timeout: 60_000 });
  const [session] = await core.request("session.list", { project_id: projectId });
  run.session = session;
  const terminal = await core.request("terminal.create", { session_id: session.id });
  run.terminal = new Terminal(terminal.id);
  await run.terminal.follow(core);
  await until("the shell's prompt", 30_000, async () => run.terminal.text.includes(">"));
  await run.terminal.input(`${LOOP}\r`);
  await until("the terminal to count", 30_000, async () => run.terminal.numbers().length > 20);
}

/** Notes in the page when each new number shows, for `shownAt`. */
const recordNumbers = (page) =>
  page.evaluate(() => {
    const shown = (window.__shown = []);
    let last = 0;
    new MutationObserver(() => {
      const numbers = [...document.querySelectorAll(".assistant")].map((e) => e.innerText).join(" ").match(/\d+/g) ?? [];
      const now = Number(numbers.at(-1) ?? 0);
      if (now > last) shown.push((last = now) && Date.now());
    }).observe(document.body, { subtree: true, childList: true, characterData: true });
  });
const shownAt = (page) => page.evaluate(() => window.__shown);

/** The longest time the numbers on screen stood still, from the last one before `since` on. */
function longestPause(times, since) {
  const from = times.findLastIndex((t) => t < since);
  const kept = times.slice(Math.max(0, from));
  return Math.max(0, ...kept.slice(1).map((t, i) => t - kept[i]));
}

/** Waits until `page` has shown `more` numbers after `since`, and returns when it showed each. */
async function numbersAfter(page, since, more = 5) {
  return until("the numbers to run on", 60_000, async () => {
    const times = await shownAt(page);
    return times.filter((t) => t > since).length >= more ? times : undefined;
  });
}

/** Checks after an update or a crash. */
async function checkCarriedOn(run, { kind, before, gapSent }) {
  const { layout, page } = run;
  const { pid: newCore, core } = await reopen(layout, before.core);
  run.core = core;
  const after = helperTree(layout);
  if (after.helper !== before.helper) fail(`the helper changed: ${before.helper} -> ${after.helper}`);
  if (after.claude.join() !== before.claude.join()) fail(`the fake claude changed: ${before.claude} -> ${after.claude}`);
  if (after.shells.join() !== before.shells.join()) fail(`the shell changed: ${before.shells} -> ${after.shells}`);
  log(`${kind}: helper ${after.helper}, fake claude ${after.claude}, shell ${after.shells} kept; core ${before.core} -> ${newCore}`);

  await run.terminal.follow(core);
  if (kind === "update") {
    await page.getByRole("button", { name: "Allow once" }).click();
  }
  const runningCard = page.locator('section[aria-label="Running"]');
  await runningCard.getByRole("img", { name: "Running" }).first().waitFor({ timeout: 30_000 });
  await until(`the count to reach ${COUNT_TO}`, 120_000, async () => (await lastShown(page)) >= COUNT_TO, 500);
  await until("the turn to end", 30_000, async () => (await page.getByRole("button", { name: "Stop" }).count()) === 0, 500);
  const numbers = await shownNumbers(page);
  const expected = Array.from({ length: COUNT_TO }, (_, i) => i + 1);
  if (numbers.join() !== expected.join()) {
    fail(`the chat does not read exactly 1 to ${COUNT_TO}: ${numbers.length} numbers, ${numbers.slice(0, 5)}..${numbers.slice(-5)}`);
  }
  if ((await page.getByText("Starting Claude again", { exact: false }).count()) > 0) fail("the chat says Starting Claude again");
  if (gapSent) {
    const sent = await until("the message sent in the gap", 30_000, async () => {
      const n = await page.locator(".user-text", { hasText: GAP_MESSAGE }).count();
      return n > 0 ? n : undefined;
    }).catch(() => 0);
    if (sent !== 1) fail(`the message sent in the old window during the swap shows ${sent} times`);
    log(`${kind}: the message sent in the old window during the swap arrived once`);
  }
  log(`${kind}: the chat reads exactly 1 to ${COUNT_TO}, no "Starting Claude again"`);

  const counted = run.terminal.numbers();
  const broken = run.terminal.broken();
  if (broken !== undefined) fail(`the terminal's numbers break at ${broken.from} -> ${broken.to}: ${broken.raw}`);
  if (!(counted[0] <= before.counted && counted.at(-1) > before.counted + 20)) {
    fail(`the terminal's numbers ${counted[0]}..${counted.at(-1)} do not span the change at ${before.counted}`);
  }
  await run.terminal.input("\x03");
  await sleep(500);
  await run.terminal.ran("echo after", "after");
  await core.request("terminal.resize", { terminal_id: run.terminal.id, cols: 101, rows: 31 });
  await run.terminal.ran("$Host.UI.RawUI.WindowSize.Width", "101");
  log(`${kind}: the terminal counted ${counted[0]}..${counted.at(-1)} unbroken; echo after and the resize work`);

  await runningCard.getByRole("img", { name: "Done" }).first().waitFor({ timeout: 90_000 });
  log(`${kind}: the background agent ran on and shows done`);
}

/** The run's logs, kept outside the scratch folder that goes. */
function keepLogs(run, name) {
  const logs = join(tmpdir(), `feresa-helper-e2e-${name}-logs`);
  rmSync(logs, { recursive: true, force: true });
  if (existsSync(join(run.layout.dataDir, "logs"))) cpSync(join(run.layout.dataDir, "logs"), logs, { recursive: true });
  return logs;
}

/** What the page showed and the logs when a step failed. */
async function keepEvidence(run, name) {
  const path = join(tmpdir(), `feresa-helper-e2e-${name}-failed.png`);
  if (await run.page?.screenshot({ path }).then(() => true, () => false)) log(`the page as it failed: ${path}`);
  log(`its logs: ${keepLogs(run, name)}`);
}

/** Steps 1 to 3. */
async function updateRun(built) {
  const run = await setUp(built, { update: true });
  try {
    // The banner first: the turn must still run when Update is clicked.
    await run.page.getByRole("status").getByText("Update ready").waitFor({ timeout: 90_000 });
    await startWork(run);
    const before = { core: run.corePid, ...helperTree(run.layout) };
    if (before.claude.length !== 1 || before.shells.length !== 1) fail(`the helper runs ${JSON.stringify(before)}`);
    await until("the count to pass 30", 60_000, async () => (await lastShown(run.page)) > 30);
    const old = run.page;
    before.counted = Math.max(...run.terminal.numbers());
    const lastBefore = await lastShown(old);
    await recordNumbers(old);
    const clickedAt = await clickUpdate(old);
    // What the owner may do in the old window before it goes: send.
    const box = old.getByRole("textbox", { name: "Message" });
    const gapSent = box
      .fill(GAP_MESSAGE, { timeout: 2_000 })
      .then(() => box.press("Enter", { timeout: 2_000 }))
      .then(
        () => true,
        () => false,
      );
    // The new window paints hidden and takes the old one's place once it shows the same content,
    // and the old one exits then. The old window reconnects to the new core meanwhile and shows
    // its numbers until it goes. The new page joins the old one's browser when it can.
    let oldGone;
    let newShown;
    let oldTimes = [];
    let oldLast = lastBefore;
    let dialog = false;
    let fresh;
    await until("the new window to take over", 60_000, async () => {
      oldGone ??= alive(run.window) ? undefined : Date.now();
      if (oldGone === undefined) {
        const [times, shown, dialogs] = await Promise.all([shownAt(old), lastShown(old), old.getByRole("dialog").count()]).catch(
          () => [oldTimes, oldLast, 0],
        );
        [oldTimes, oldLast] = [times, shown];
        dialog ||= dialogs > 0;
      }
      if (fresh === undefined) {
        fresh = run.browser
          .contexts()
          .flatMap((c) => c.pages())
          .find((p) => p !== old && p.url().startsWith("http://tauri.localhost"));
        if (fresh !== undefined) await recordNumbers(fresh).catch(() => (fresh = undefined));
      }
      if (fresh !== undefined && newShown === undefined && (await lastShown(fresh).catch(() => 0)) > oldLast) newShown = Date.now();
      return oldGone !== undefined && (newShown !== undefined || fresh === undefined);
    }, 50);
    if (dialog) fail("a seamless update showed a dialog");
    const sent = await gapSent;
    log(`update: no dialog${sent ? ", a message sent in the old window right after the click" : ""}`);    if (fresh !== undefined) {
      const times = await fresh.evaluate(() => ({
        origin: performance.timeOrigin,
        paint: performance.getEntriesByName("feresa-first-paint")[0]?.startTime,
      }));
      log(
        `update: after the click the new page began at ${Math.round(times.origin - clickedAt)} ms, first painted at ` +
          `${Math.round(times.origin + (times.paint ?? Number.NaN) - clickedAt)} ms, showed a new number at ` +
          `${newShown === undefined ? "-" : newShown - clickedAt} ms; the old window went at ${oldGone - clickedAt} ms`,
      );
      run.page = fresh;
    } else {
      await run.browser.close().catch(() => {});
      ({ browser: run.browser, page: run.page } = await attach(run.port, null));
    }
    // On screen: the old window's numbers until it went, then the new one's. A new page in a
    // browser of its own is timed from reaching it, so the gap is no shorter than it was.
    const onScreen = oldTimes.filter((t) => t < oldGone);
    if (newShown !== undefined) {
      onScreen.push(Math.max(oldGone, newShown));
      const at = onScreen.at(-1);
      onScreen.push(...(await numbersAfter(run.page, at, 3)).filter((t) => t > at));
    } else onScreen.push(await until("the next number", 30_000, async () => ((await lastShown(run.page)) > oldLast ? Date.now() : undefined), 50));
    const gap = longestPause(onScreen, clickedAt);
    log(`update: the numbers on screen stood still for at most ${gap} ms around the swap`);
    // Looked for at once: it goes after 5 s in front, and the debugging connection counts as in front.
    const pill = run.page
      .getByRole("status")
      .getByText("Updated, nothing was stopped", { exact: true })
      .waitFor({ timeout: 10_000 })
      .then(
        () => true,
        () => false,
      );
    await checkCarriedOn(run, { kind: "update", before, gapSent: sent });
    if (!(await pill)) fail('the new window did not say "Updated, nothing was stopped"');
    log('update: "Updated, nothing was stopped" showed');
    return gap;
  } catch (error) {
    await keepEvidence(run, "update");
    throw error;
  } finally {
    keepLogs(run, "update");
    await run.browser?.close().catch(() => {});
    run.core?.close();
    await cleanUp(run.layout);
  }
}

/** Step 4, then 5 and 6 on the same install. */
async function crashRun(built) {
  const run = await setUp(built);
  const { layout } = run;
  try {
    await startWork(run);
    await run.page.getByRole("button", { name: "Allow once" }).click();
    await run.page.locator('section[aria-label="Running"]').getByRole("img", { name: "Running" }).first().waitFor({ timeout: 30_000 });
    const before = { core: run.corePid, ...helperTree(layout) };
    if (before.claude.length !== 1 || before.shells.length !== 1) fail(`the helper runs ${JSON.stringify(before)}`);
    await until("the count to pass 30", 60_000, async () => (await lastShown(run.page)) > 30);
    before.counted = Math.max(...run.terminal.numbers());
    await recordNumbers(run.page);
    await sleep(1_000);
    const killedAt = Date.now();
    spawnSync("taskkill", ["/PID", String(before.core), "/F"]);
    log(`crash: killed core ${before.core} mid-stream`);
    const gap = longestPause(await numbersAfter(run.page, killedAt), killedAt);
    log(`crash: the numbers on screen stood still for at most ${gap} ms around the kill`);
    await checkCarriedOn(run, { kind: "crash", before, gapSent: false });

    // 5. A helper the staged core cannot speak to: today's restart, asked first.
    const box = run.page.getByRole("textbox", { name: "Message" });
    await box.fill(`count to ${COUNT_TO} slowly`);
    await run.page.getByRole("button", { name: "Send" }).click();
    await run.page.getByRole("button", { name: "Allow once" }).waitFor({ timeout: 60_000 });
    await run.terminal.input(`${LOOP}\r`);
    const restartBefore = { core: coreFile(layout).pid, ...helperTree(layout) };
    stage(layout, { desktop: true, core: true, helperProtocol: [99, 99] });
    await clickUpdate(run.page);
    const dialog = run.page.getByRole("dialog", { name: "Update and restart Feresa?" });
    const body = "Running now: 1 agent working, 1 terminal. Agents and terminals stop and carry on after the restart.";
    await dialog.getByText(body, { exact: true }).waitFor({ timeout: 10_000 });
    const buttons = await dialog.getByRole("button").allInnerTexts();
    for (const label of ["Cancel", "Update when nothing is running", "Update and restart"]) {
      if (!buttons.map((b) => b.trim()).includes(label)) fail(`the dialog has no ${label} button: ${buttons}`);
    }
    await dialog.getByRole("button", { name: "Update and restart" }).click();
    log("restart: the dialog lists 1 agent working, 1 terminal");
    await until("the old core to exit", 60_000, async () => !running(restartBefore.core));
    await until("the old window to exit", 60_000, async () => !alive(run.window));
    await run.browser.close().catch(() => {});
    ({ browser: run.browser, page: run.page } = await attach(run.port, null));
    const restarted = await reopen(layout, restartBefore.core);
    run.core.close();
    run.core = restarted.core;
    await run.page.getByRole("status").getByText("Feresa updated.", { exact: true }).waitFor({ timeout: 30_000 });
    for (const pid of [restartBefore.helper, ...restartBefore.claude, ...restartBefore.shells]) {
      if (running(pid)) fail(`pid ${pid} from before the restart still runs`);
    }
    await until("a helper again", 30_000, async () => coreFile(layout).helper && helperFile(layout).pid !== restartBefore.helper);
    log(`restart: core ${restartBefore.core} -> ${restarted.pid}, helper ${restartBefore.helper} -> ${helperFile(layout).pid}, "Feresa updated." shows`);

    // 6. Quit from the tray, while an agent and a shell run.
    await run.page.getByRole("textbox", { name: "Message" }).waitFor({ timeout: 30_000 });
    await until("the chat to be idle", 60_000, async () => (await run.page.getByRole("button", { name: "Stop" }).count()) === 0, 500);
    await run.page.getByRole("textbox", { name: "Message" }).fill(`count to ${COUNT_TO} slowly`);
    await run.page.getByRole("button", { name: "Send" }).click();
    await run.page.getByRole("button", { name: "Allow once" }).waitFor({ timeout: 60_000 });
    const terminals = await run.core.request("terminal.list", { session_id: run.session.id });
    if (!terminals.some((t) => t.status === "running")) await run.core.request("terminal.create", { session_id: run.session.id });
    const tree = await until("the helper to run the fake claude and a shell", 30_000, async () => {
      const now = helperTree(layout);
      return now.claude.length > 0 && now.shells.length > 0 ? now : undefined;
    });
    await run.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("plugin:event|emit", { event: "feresa://quit", payload: null }));
    const quit = run.page.getByRole("dialog", { name: "Quit Feresa?" });
    await quit.getByRole("button", { name: "Quit" }).click({ timeout: 10_000 });
    const quitAt = Date.now();
    const pids = [tree.helper, ...tree.claude, ...tree.shells];
    const gone = await until("the helper, the fake claude and the shell to end", 30_000, async () =>
      pids.every((pid) => !running(pid)) ? Date.now() - quitAt : undefined,
    100);
    if (gone > QUIT_LIMIT_MS) fail(`Quit left them running ${gone} ms`);
    log(`quit: helper ${tree.helper}, fake claude ${tree.claude}, shell ${tree.shells} gone ${gone} ms after Quit`);
    return gap;
  } catch (error) {
    await keepEvidence(run, "crash");
    throw error;
  } finally {
    await run.browser?.close().catch(() => {});
    run.core?.close();
    await cleanUp(layout);
  }
}

const privateBytes = (pid) => Number(ps(`(Get-Process -Id ${pid}).PrivateMemorySize64`));

/** Step 7 on one install: the first text of each send in ms, and the memory at rest. */
async function speedRun(built, helper) {
  const run = await setUp(built, { helper });
  const { layout, core } = run;
  try {
    const session = await core.request("session.create", { project_id: run.projectId });
    const thread = await core.request("thread.create", { session_id: session.id, agent: "claude" });
    await core.request("thread.open", { thread_id: thread.id });
    let waiting;
    core.on("thread.event", ({ thread_id, event }) => {
      if (thread_id !== thread.id || waiting === undefined) return;
      // A one-piece answer comes as the item itself; longer ones go on as deltas.
      const text = event.type === "text_delta" || (event.type === "upsert" && event.item.body.type === "assistant_text");
      if (text && waiting.first === undefined) waiting.first = performance.now() - waiting.at;
      if (event.type === "turn_ended") waiting.done();
    });
    const send = () =>
      new Promise((done, failed) => {
        waiting = { at: performance.now(), done };
        core.request("thread.send", { thread_id: thread.id, text: "hi", images: [], mentions: [] }).catch(failed);
      }).then(() => waiting.first);
    // The first send starts Claude Code; only the ones after it are timed.
    await send();
    await sleep(500);
    const times = [];
    for (let i = 0; i < FIRST_WORD_SENDS; i++) {
      times.push(await send());
      await sleep(100);
    }
    await sleep(3_000);
    const corePid = coreFile(layout).pid;
    const memory = { core: privateBytes(corePid) };
    if (helper) memory.helper = privateBytes(helperFile(layout).pid);
    return { times, memory };
  } finally {
    await run.browser?.close().catch(() => {});
    core.close();
    await cleanUp(layout);
  }
}

const mb = (bytes) => `${(bytes / 1024 / 1024).toFixed(1)} MB`;

let failed = false;
const layout = scratchLayout("feresa-helper-e2e-build-");
try {
  refuseBesideFeresaDev();
  // `--no-build` takes the programs last built into target\next as they are.
  const reuse = process.argv.includes("--no-build");
  log(reuse ? "using what target\\next holds" : "building Feresa Dev and the fake claude into target\\next");
  const built = reuse ? BUILT : buildDev(layout);
  const fake = reuse ? { status: 0 } : spawnSync("cargo", ["build", "-p", "feresa-agents", "--bin", "feresa-fake-claude", "--target-dir", join(repo, "target", "next")], {
    stdio: "inherit",
    cwd: repo,
  });
  if (!reuse && fake.status !== 0) fail("building the fake claude failed");

  const gaps = [];
  if (only === undefined || only === "update") for (let i = 0; i < gapRuns; i++) gaps.push(await updateRun(built));
  const crashGap = only === undefined || only === "crash" ? await crashRun(built) : undefined;
  log(`gaps after a click: ${gaps.join(", ")} ms (median ${median(gaps)}); after a crash: ${crashGap} ms`);
  const over = [...gaps, crashGap ?? 0].filter((gap) => gap > GAP_LIMIT_MS);
  if (over.length > 0) fail(`the numbers on screen stood still past ${GAP_LIMIT_MS} ms: ${over.join(", ")} ms`);
  if (only === undefined || only === "speed") await speedChecks(built);
  log(only === undefined ? "every step passed" : `the ${only} part passed`);
} catch (error) {
  failed = true;
  console.error(`[helper-e2e] FAILED: ${error.stack ?? error.message}`);
} finally {
  rmSync(layout.scratch, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
  process.exit(failed ? 1 : 0);
}

async function speedChecks(built) {
  const through = await speedRun(built, true);
  const local = await speedRun(built, false);
  if ([...through.times, ...local.times].some((ms) => typeof ms !== "number")) fail("a send got no text back");
  const [helperMedian, localMedian] = [median(through.times), median(local.times)];
  log(
    `first text after a send: through the helper median ${helperMedian.toFixed(1)} ms, running children itself ${localMedian.toFixed(1)} ms ` +
      `(${FIRST_WORD_SENDS} sends each)`,
  );
  log(
    `memory at rest: helper ${mb(through.memory.helper)}; core with the helper ${mb(through.memory.core)}, ` +
      `core running children itself ${mb(local.memory.core)}`,
  );
  if (through.memory.helper >= MEMORY_LIMIT) fail(`the helper's private memory at rest is ${mb(through.memory.helper)}`);
  if (Math.abs(helperMedian - localMedian) > FIRST_WORD_NOISE_MS) {
    fail(`the first word through the helper is ${(helperMedian - localMedian).toFixed(1)} ms off the direct path`);
  }
}

