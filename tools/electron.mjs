// Feresa's Electron window, beside today's Tauri one and in scratch folders.
//
//   node tools/electron.mjs build            the core and its programs, today's window and this one, optimised, into target/trial
//   node tools/electron.mjs pack             this window again, around the programs that are there
//   node tools/electron.mjs check [names]    the checks in tools/electron/checks, off the screen
//   node tools/electron.mjs measure [runs]   start time, typing delay, memory and size of both, off the screen
//   node tools/electron.mjs open electron|tauri    opens one to try by hand

import { readdirSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { refuseBesideFeresaDev, repo, sleep } from "./e2e-lib.mjs";
import { App, APPS, build, fail, pack, packed, PROGRAMS, serve, target, withApp } from "./electron/app.mjs";

const median = (list) => [...list].sort((a, b) => a - b)[Math.floor(list.length / 2)];
const round = (n) => Math.round(n * 10) / 10;

async function check(names) {
  const all = readdirSync(join(repo, "tools", "electron", "checks")).map((file) => file.replace(".mjs", ""));
  const failed = [];
  // Each has a window and folders of its own, so they run side by side.
  await Promise.all(
    (names.length > 0 ? names : all).map(async (name) => {
      const { default: run } = await import(`./electron/checks/${name}.mjs`);
      await run((text) => console.log(`ok  ${name}: ${text}`)).catch((error) => failed.push(`${name}: ${error.stack}`));
    }),
  );
  if (failed.length > 0) fail(failed.join("\n"));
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

const [what, ...more] = process.argv.slice(2);
const work = {
  build,
  pack,
  check: () => check(more),
  measure: () => measure(more[0] === undefined ? undefined : Number(more[0])),
  open: () => openByHand(more[0]),
}[what];
if (work === undefined) fail("say build, pack, check, measure or open");
await work();
process.exit(0);
