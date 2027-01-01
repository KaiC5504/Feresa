// Feresa's window in scratch folders, beside the owner's.
//
//   node tools/electron.mjs build            the core and its programs, optimised, and the window, into target/trial
//   node tools/electron.mjs pack             the window again, around the programs that are there
//   node tools/electron.mjs check [names]    the checks in tools/electron/checks, off the screen
//   node tools/electron.mjs measure [runs]   start time, typing delay, memory and size, off the screen
//   node tools/electron.mjs rest [seconds]   the processor time while nothing happens, off the screen
//   node tools/electron.mjs open             opens it to try by hand

import { spawn } from "node:child_process";
import { once } from "node:events";
import { readdirSync, statSync, writeFileSync } from "node:fs";
import { availableParallelism, tmpdir } from "node:os";
import { join } from "node:path";
import { refuseBesideFeresaDev, repo, sleep } from "./e2e-lib.mjs";
import { App, build, fail, pack, packed, PROGRAMS, serve, target, withApp } from "./electron/app.mjs";
import { rest } from "./electron/rest.mjs";

/** Each opens windows with a core and agents of their own. With many more at once, what a check times tells of the others. */
const AT_ONCE = Math.max(2, Math.floor(availableParallelism() / 3));

const median = (list) => [...list].sort((a, b) => a - b)[Math.floor(list.length / 2)];
const round = (n) => Math.round(n * 10) / 10;

async function check(names) {
  const all = readdirSync(join(repo, "tools", "electron", "checks")).map((file) => file.replace(".mjs", ""));
  const runs = new Map();
  for (const name of names.length > 0 ? names : all) {
    const [file, part] = name.split(".");
    const { default: whole, parts } = await import(`./electron/checks/${file}.mjs`);
    if (part !== undefined) runs.set(name, parts[part]);
    else if (whole) runs.set(name, whole);
    else for (const [one, run] of Object.entries(parts)) runs.set(`${file}.${one}`, run);
  }
  if (runs.size === 1) {
    const [[name, run]] = runs;
    return run((text) => console.log(`ok  ${name}: ${text}`)).catch((error) => fail(`${name}: ${error.stack}`));
  }
  // Several at once, each in a program of its own: one that waits for a command would hold up the others.
  const failed = [];
  const env = { FERESA_CHECK_PATIENCE: "4", ...process.env };
  const waiting = [...runs.keys()];
  const next = async () => {
    for (let name = waiting.shift(); name !== undefined; name = waiting.shift()) {
      const [status] = await once(spawn(process.execPath, [import.meta.filename, "check", name], { stdio: "inherit", env }), "exit");
      if (status !== 0) failed.push(name);
    }
  };
  await Promise.all(Array.from({ length: AT_ONCE }, next));
  if (failed.length > 0) fail(`failed: ${failed.join(", ")}`);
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
  const result = { cold: [], again: [], rounds: [] };
  try {
    for (let round = 0; round < 2; round++) {
      await withApp(async (app) => {
        await app.start();
        await app.addProject();
        await app.stop();
        for (let i = 0; i < runs; i++) {
          await app.start();
          result.cold.push(await app.startTimes());
          await app.closeWindow();
          await app.start();
          result.again.push(await app.startTimes());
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
        const seen = { rest, idle, streaming, withPage: app.memory(), hz: await rate(app) };
        result.rounds.push(seen);
        console.log(JSON.stringify(seen));
      });
    }
  } finally {
    web.close();
  }
  const middle = (all, which) => Math.round(median(all.map((one) => one[which])));
  console.table({
    "cold start ms": middle(result.cold, "first"),
    "cold, all drawn": middle(result.cold, "largest"),
    "start again ms": middle(result.again, "first"),
    "again, all drawn": middle(result.again, "largest"),
    "size in MB, without the core and helper": sizeOf(packed),
  });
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
async function openByHand() {
  const app = new App(join(tmpdir(), "feresa-trial-by-hand"));
  app.spawn();
  await app.addProject();
  app.window.unref();
  console.log('It is open. Its answers come from the fake claude: try "count to 900 slowly" and type meanwhile.');
}

const [what, ...more] = process.argv.slice(2);
const work = {
  build,
  pack,
  check: () => check(more),
  measure: () => measure(more[0] === undefined ? undefined : Number(more[0])),
  rest: () => rest(more[0] === undefined ? undefined : Number(more[0])),
  open: openByHand,
}[what];
if (work === undefined) fail("say build, pack, check, measure, rest or open");
await work();
process.exit(0);
