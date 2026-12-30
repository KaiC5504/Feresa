// End-to-end check of an update that only the core is part of, on Feresa Dev in scratch folders, with the fake claude.
//
//   node tools/core-switch-e2e.mjs [--swaps N] [--only swaps|helper|sends|differs|crash|silent] [--no-build]
//
// Builds the debug app into target\next (tools/update.ps1 -Dev) and the fake claude beside it, then, each on a fresh
// scratch install started with FERESA_NO_FOCUS=1:
//   swaps    a turn counts, a terminal prints numbers and something is typed into the message box the whole time, while
//            N builds whose core alone differs are staged one after the other. Each goes in by itself: no click, no
//            dialog, the same window and page. The numbers on screen never stand still past GAP_LIMIT_MS, or on a busy
//            PC past what it does without a swap (limitHere), the chat and the terminal skip and repeat nothing, no key is
//            lost, the helper and what it runs keep their pids, and of the cores before only spares are left, which end
//            by themselves;
//   helper   the same with a new helper in every build, which takes over the agent and the shell as they run;
//   sends    the same as swaps, with a message sent every second;
//   differs  a core that reads the data differently is taken out again and offered with a button, which puts it in;
//   crash    a core that fails right after its turn gives way to the one before, which goes on with the same process,
//            and whose program is back in place;
//   silent   a core that never gets ready is ended and offered with a button.
// It only ever stops processes it started, by pid.

import { cpSync, mkdirSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  attach,
  BUILT,
  buildDev,
  buildFakeClaude,
  childrenOf,
  cleanUp,
  CORE,
  Core,
  coreFile,
  FAKE,
  helperFile,
  installDev,
  launch,
  leave,
  processes,
  scratchLayout,
  sleep,
  stage,
  stamp,
  until,
} from "./e2e-lib.mjs";

/** The fake claude writes a number every 50 ms. */
const GAP_LIMIT_MS = 400;
/** How far around a swap its pause is looked for. */
const AROUND_MS = 1_000;
/** The window looks for a staged build once a minute, and a busy PC takes a while to warm a core up. */
const TAKES_OVER_WITHIN_MS = 150_000;
const NUMBER_EVERY_MS = 50;
/** How many letters a message has that is sent while the cores change. */
const MESSAGE = 30;
const LOOP = "for ($i=0;;$i++){ $i; Start-Sleep -m 50 }";

const option = (name) => (process.argv.includes(name) ? process.argv[process.argv.indexOf(name) + 1] : undefined);
const swaps = Number(option("--swaps")) || 8;
const only = option("--only");
const log = (line) => console.log(`[core-switch-e2e] ${line}`);
const fail = (why) => {
  throw new Error(why);
};

const corePrograms = (layout) => processes(CORE).filter(({ path }) => path.startsWith(layout.scratch));
const updateButton = (page) => page.getByRole("status").getByRole("button", { name: "Update", exact: true });

async function setUp(built, fault = "") {
  const layout = scratchLayout("feresa-core-switch-e2e-");
  try {
    return await startOn(layout, built, fault);
  } catch (error) {
    await cleanUp(layout);
    throw error;
  }
}

async function startOn(layout, built, fault) {
  const project = join(layout.scratch, "project");
  mkdirSync(project, { recursive: true });
  installDev(layout, built);
  const env = { FERESA_CLAUDE_EXE: FAKE, FAKE_CLAUDE_INTERVAL_MS: String(NUMBER_EVERY_MS), FAKE_CLAUDE_TASK_MS: "1000", FERESA_NEXT_FAULT: fault };
  const app = await launch(layout, env);
  const { browser, page } = await attach(layout);
  const run = { layout, browser, page, window: app.pid, core: coreFile(layout).pid };
  layout.started.add(run.core);
  run.name = readdirSync(join(layout.dataDir, "window"))[0];
  const core = await Core.open(layout);
  await core.request("project.add", { path: project });
  run.client = core;
  return run;
}

/** Starts a turn that counts for as long as the check may take, and a terminal that does too. */
async function startWork(run, countTo) {
  const { page, client } = run;
  await page.getByRole("button", { name: /^New session in / }).first().click();
  const box = page.getByRole("textbox", { name: "Message" });
  await box.fill(`count to ${countTo} slowly`);
  await page.getByRole("button", { name: "Send" }).click();
  await page.getByRole("button", { name: "Allow once" }).click({ timeout: 60_000 });
  const [project] = await client.request("project.list", {});
  const [session] = await client.request("session.list", { project_id: project.id });
  const { id } = await client.request("terminal.create", { session_id: session.id });
  run.terminal = id;
  run.session = session.id;
  await until("the shell's prompt", 30_000, async () => (await scrollback(client, id)).includes(">"));
  await client.request("terminal.input", { terminal_id: id, data: `${LOOP}\r` });
  await until("the count to run", 60_000, async () => (await shownNumbers(page)).length > 20);
}

const scrollback = async (client, id) => (await client.request("terminal.attach", { terminal_id: id })).scrollback;

const shownNumbers = (page) =>
  page.evaluate(() => [...document.querySelectorAll(".assistant")].map((e) => e.innerText).join("\n").match(/\d+/g)?.map(Number) ?? []);

/** Notes when each new number shows, everything the window says about its core, and every dialog. */
const watchPage = (page) =>
  page.evaluate(() => {
    const seen = (window.__seen = { shown: [], said: [] });
    let last = 0;
    new MutationObserver(() => {
      const numbers = [...document.querySelectorAll(".assistant")].map((e) => e.innerText).join(" ").match(/\d+/g) ?? [];
      const now = Number(numbers.at(-1) ?? 0);
      if (now > last) seen.shown.push((last = now) && Date.now());
      for (const element of document.querySelectorAll("[role=status], [role=alert], [role=dialog]")) {
        const text = element.innerText.trim();
        if (text !== "" && !seen.said.includes(text)) seen.said.push(text);
      }
    }).observe(document.body, { subtree: true, childList: true, characterData: true });
  });

/** Stages a build whose core alone differs. */
const stageCore = (run, helper = false) => stage(run.layout, { desktop: false, core: true, helper, window: run.name });

/** On a busy PC the numbers stand still without a swap too. The limit is then what nine in ten stretches as long as the
 * one around a swap stay under, apart from those in which an update warms up. */
function limitHere(pauses, swapTimes, stagedTimes) {
  const worst = new Map();
  for (const { at, ms } of pauses) {
    if (swapTimes.some((swap, i) => at > stagedTimes[i] && at < swap + AROUND_MS)) continue;
    const stretch = Math.floor(at / (2 * AROUND_MS));
    worst.set(stretch, Math.max(ms, worst.get(stretch) ?? 0));
  }
  const sorted = [...worst.values()].sort((a, b) => a - b);
  return Math.max(GAP_LIMIT_MS, sorted[Math.floor(sorted.length * 0.9)] ?? 0);
}

function judgePauses(shown, times, staged) {
  const pauses = shown.slice(1).map((at, i) => ({ at, ms: at - shown[i] }));
  const around = times.map((time) => Math.max(...pauses.filter(({ at }) => at > time - AROUND_MS && at < time + AROUND_MS).map(({ ms }) => ms)));
  const calm = pauses.filter(({ at }) => times.every((time) => Math.abs(at - time) > AROUND_MS)).map(({ ms }) => ms).sort((a, b) => a - b);
  log(`swaps: ${swaps} cores went in by themselves; the numbers on screen stood still for at most ${around.join(", ")} ms`);
  log(`swaps: without a swap the worst pause is ${calm.at(-1)} ms, the median ${calm[calm.length >> 1]} ms`);
  if (!around.every(Number.isFinite)) fail("no numbers showed around a swap");
  const limit = limitHere(pauses, times, staged);
  if (limit > GAP_LIMIT_MS) log(`swaps: this PC is too busy for the limit of ${GAP_LIMIT_MS} ms, so ${limit} ms holds`);
  if (Math.max(...around) > limit) fail(`the numbers on screen stood still past ${limit} ms`);
}

async function judgeSent(run, sent) {
  const [chat] = await run.client.request("thread.list", { session_id: run.session });
  const queued = await until("every message sent", 10_000, async () => {
    const items = await run.client.request("thread.items", { thread_id: chat.id, start: 0, limit: 1_000 });
    const texts = items.filter(({ body }) => body.type === "user_message" && body.queued).map(({ body }) => body.text);
    return texts.length >= sent.length ? texts : undefined;
  });
  if (queued.join() !== sent.join()) fail(`sent were ${sent}, and queued are ${queued}`);
  log(`swaps: all ${sent.length} messages typed and sent meanwhile are there once, in order`);
  if (sent.length < 5) fail("too few messages were sent");
}

async function swapsRun(built, { sends = false, helper: changesHelper = false } = {}) {
  const run = await setUp(built);
  const { layout, page, client } = run;
  try {
    // Room for what each swap takes, and more: the turn must not end before the last one.
    await startWork(run, 20 * 60 * 20);
    const helper = helperFile(layout).pid;
    const kept = childrenOf(helper).filter(({ name }) => name !== CORE).map(({ pid }) => pid);
    if (kept.length < 2) fail(`the helper runs ${kept.length} programs`);
    await watchPage(page);
    const timeOrigin = await page.evaluate(() => performance.timeOrigin);
    client.close();

    const box = page.getByRole("textbox", { name: "Message" });
    await box.click();
    let typed = "";
    const sent = [];
    let isTyping = true;
    const typing = (async () => {
      while (isTyping) {
        // Sent, it queues behind the turn that counts.
        if (sends && typed.length === MESSAGE) {
          await page.keyboard.press("Enter");
          sent.push(typed);
          typed = "";
        }
        const key = "abcdefghijklmnopqrstuvwxyz"[(sent.length + typed.length) % 26];
        await page.keyboard.type(key);
        typed += key;
        await sleep(40);
      }
    })();
    // Awaited below; a run that fails before that closes the page under it.
    typing.catch(() => {});

    const cores = [run.core];
    const times = [];
    const staged = [];
    for (let swap = 1; swap <= swaps; swap++) {
      staged.push(Date.now());
      const manifest = stageCore(run, changesHelper);
      const pid = await until(`core ${swap} to take over`, TAKES_OVER_WITHIN_MS, async () => {
        const now = coreFile(layout).pid;
        return now === cores.at(-1) ? undefined : now;
      }, 5);
      times.push(Date.now());
      layout.started.add(pid);
      cores.push(pid);
      if (coreFile(layout).went_back) fail(`core ${swap} failed, and the one before went on`);
      if (stamp(join(layout.install, CORE)).sha256 !== manifest.core.sha256) fail("the installed core is not the staged one");
      await sleep(1_000);
    }
    isTyping = false;
    await typing;

    const { shown, said } = await page.evaluate(() => window.__seen);
    // The queue pushes the count out of the window, which then no longer draws it.
    if (!sends) judgePauses(shown, times, staged);
    const text = await box.evaluate((e) => e.value ?? e.innerText);
    if (text !== typed) fail(`"${typed}" was typed, and "${text}" is there`);
    const strange = said.filter((it) => it !== "Updated, nothing was stopped");
    if (strange.length > 0) fail(`the window said ${JSON.stringify(strange)}`);
    if ((await page.evaluate(() => performance.timeOrigin)) !== timeOrigin) fail("the page was loaded again");
    process.kill(run.window, 0);

    if (!sends) {
      const numbers = await shownNumbers(page);
      const broken = numbers.findIndex((n, i) => i > 0 && n !== numbers[i - 1] + 1);
      if (numbers.length < 100) fail(`the chat shows ${numbers.length} numbers`);
      if (broken !== -1) fail(`the chat goes from ${numbers[broken - 1]} to ${numbers[broken]}`);
      log(`swaps: the chat counts ${numbers[0]} to ${numbers.at(-1)} without a break`);
    }

    run.client = await Core.open(layout);
    if (sends) await judgeSent(run, sent);
    if ((helperFile(layout).pid === helper) === changesHelper) fail(`the helper is ${changesHelper ? "still the same" : "another"}`);
    // Started by the first helper, whichever runs now: Windows keeps that as their parent.
    const now = childrenOf(helper).map(({ pid }) => pid);
    if (kept.some((pid) => !now.includes(pid))) fail(`the helper ran ${kept}, and now ${now}`);
    // Its screen is painted again now and then, so a number may come twice but none is left out.
    const printed = new Set((await scrollback(run.client, run.terminal)).match(/\d+/g).map(Number));
    const last = Math.max(...[...printed].filter((n) => printed.has(n - 1) && printed.has(n - 2)));
    const missing = Array.from({ length: Math.min(last, 500) }, (_, i) => last - i).filter((n) => !printed.has(n));
    if (missing.length > 0) fail(`the terminal left out ${missing}`);
    log(`swaps: helper ${helper} -> ${helperFile(layout).pid}, what it ran (${kept}) runs on; the terminal counts to ${last} without a break`);

    const left = corePrograms(layout).map(({ pid }) => pid);
    if (left.some((pid) => ![cores.at(-1), cores.at(-2)].includes(pid))) fail(`of the cores ${cores} still run ${left}`);
    log(`swaps: ${left.length} of the ${cores.length} cores run, the last one and its spare`);
    return run;
  } finally {
    await end(run);
  }
}

/** A next core that cannot be used: nothing changes until the button is pressed. */
async function refusedRun(built, fault, within) {
  const run = await setUp(built, fault);
  const { layout, page } = run;
  try {
    await startWork(run, 4_000);
    await watchPage(page);
    const before = stamp(join(layout.install, CORE)).sha256;
    stageCore(run);
    await updateButton(page).waitFor({ timeout: within });
    if (coreFile(layout).pid !== run.core) fail("the core changed by itself");
    if (stamp(join(layout.install, CORE)).sha256 !== before) fail("the core from before is not back in place");
    const left = corePrograms(layout).map(({ pid }) => pid);
    if (left.join() !== String(run.core)) fail(`besides core ${run.core} still run ${left}`);
    log(`${fault}: taken out again, core ${run.core} runs on, and the button shows`);
    await updateButton(page).click();
    const pid = await until("the new core", 60_000, async () => {
      const now = coreFile(layout).pid;
      return now === run.core ? undefined : now;
    });
    layout.started.add(pid);
    const last = Math.max(...(await shownNumbers(page).catch(() => [0])));
    leave(run.browser);
    ({ browser: run.browser, page: run.page } = await attach(layout, null));
    await until("the count to run on", 30_000, async () => Math.max(0, ...(await shownNumbers(run.page))) > last + 20);
    log(`${fault}: pressed, it went in as core ${pid} and the count runs on`);
  } finally {
    await end(run);
  }
}

async function crashRun(built) {
  const run = await setUp(built, "crash");
  const { layout, page } = run;
  try {
    await startWork(run, 4_000);
    await watchPage(page);
    const before = stamp(join(layout.install, CORE)).sha256;
    stageCore(run);
    await until("the core before to go on", 60_000, async () => coreFile(layout).went_back && coreFile(layout).pid === run.core, 20);
    const at = Date.now();
    await page.getByText("went back to the version before", { exact: false }).first().waitFor({ timeout: 15_000 });
    await until("the core from before to be back in place", 15_000, async () => stamp(join(layout.install, CORE)).sha256 === before);
    await until("the count to run on", 30_000, async () => (await page.evaluate(() => window.__seen.shown.filter((it) => it > Date.now() - 1_000).length)) > 5);
    const { shown } = await page.evaluate(() => window.__seen);
    const pause = Math.max(...shown.slice(1).map((it, i) => ({ it, ms: it - shown[i] })).filter(({ it }) => it > at - 3_000).map(({ ms }) => ms));
    const numbers = await shownNumbers(page);
    const broken = numbers.findIndex((n, i) => i > 0 && n !== numbers[i - 1] + 1);
    if (broken !== -1) fail(`the chat goes from ${numbers[broken - 1]} to ${numbers[broken]}`);
    await sleep(2_000);
    const left = corePrograms(layout).map(({ pid }) => pid);
    if (left.join() !== String(run.core)) fail(`besides core ${run.core} still run ${left}`);
    log(`crash: core ${run.core} went on; the numbers stood still for at most ${pause} ms and none is missing`);
  } finally {
    await end(run);
  }
}

/** The logs of the last run, and its window as it was, kept outside the scratch folder that goes. */
async function end(run) {
  const kept = join(tmpdir(), "feresa-core-switch-e2e-last");
  rmSync(kept, { recursive: true, force: true });
  cpSync(join(run.layout.dataDir, "logs"), kept, { recursive: true });
  cpSync(join(run.layout.scratch, "window.log"), join(kept, "window.log"));
  await Promise.race([run.page.screenshot({ path: join(kept, "window.png") }).catch(() => {}), sleep(3_000)]);
  leave(run.browser);
  run.client?.close();
  await cleanUp(run.layout);
}

const PARTS = {
  swaps: swapsRun,
  helper: (built) => swapsRun(built, { helper: true }),
  sends: (built) => swapsRun(built, { sends: true }),
  differs: (built) => refusedRun(built, "differs", 60_000),
  crash: crashRun,
  silent: (built) => refusedRun(built, "silent", 90_000),
};

let failed = false;
const layout = scratchLayout("feresa-core-switch-e2e-build-");
try {
  const reuse = process.argv.includes("--no-build");
  const built = reuse ? BUILT : buildDev(layout);
  if (!reuse) buildFakeClaude();
  for (const [name, part] of Object.entries(PARTS)) if (only === undefined || only === name) await part(built);
  log(only === undefined ? "every part passed" : `the ${only} part passed`);
} catch (error) {
  failed = true;
  console.error(`[core-switch-e2e] FAILED: ${error.stack ?? error.message}`);
} finally {
  rmSync(layout.scratch, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
  process.exit(failed ? 1 : 0);
}
