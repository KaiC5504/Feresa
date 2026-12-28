// Chromium's sound process ending by itself: what plays is heard again at its volume, without the owner's doing.

import { chromium, sleep, until } from "../../e2e-lib.mjs";
import { fail, withApp } from "../app.mjs";
import { inPage, reachMain } from "../main-process.mjs";
import { LOUD, loudness, site } from "../sound.mjs";
import { forget, installFor, withProgram } from "../staging.mjs";

const NAME = "audio.mojom.AudioService";
/** A sound that breaks again sooner is left alone. */
const MENDS_AGAIN = 11_000;

const check = (part) => async (says) => {
  const web = await site();
  try {
    await withApp(async (app) => {
      const { stage } = installFor(app);
      const main = await reachMain(app);
      app.isMute = false;
      await app.start();
      const { page } = app;
      const plays = async (what, share) => {
        let last;
        await until(`${what} at ${share * 100} %`, 15_000, () => Math.abs((last = loudness(app)) / LOUD - share) < 0.06, 100).catch((error) => fail(`${error.message}, but ${(last / LOUD) * 100} %`));
      };
      const soundProcess = () => main((electron, name) => electron.app.getAppMetrics().find(({ serviceName }) => serviceName === name)?.pid, NAME);
      const crash = async () => {
        const pid = await until("the sound process", 5_000, soundProcess);
        await main((electron, pid) => process.kill(pid), pid);
        await until("the end of the sound process", 5_000, async () => (await soundProcess()) !== pid, 20);
      };
      /** In the frame that plays, which has a process of its own. */
      const inside = (script) =>
        main(
          (electron, script) =>
            electron.webContents
              .getAllWebContents()
              .flatMap(({ mainFrame }) => mainFrame.framesInSubtree)
              .find(({ url }) => url.startsWith("http://localhost"))
              .executeJavaScript(script),
          script,
        );
      const volume = async (to) => {
        await page.getByRole("button", { name: "Browser menu" }).click();
        await page.getByRole("menu", { name: "Browser menu" }).getByRole("slider", { name: "Volume" }).fill(String(to));
        await page.keyboard.press("Escape");
      };
      const goesOn = async (names, share, when) => {
        for (const name of names) {
          await inside(`solo("${name}")`);
          await plays(`"${name}" ${when}`, share);
        }
        const playing = await inside("playing()");
        if (playing !== names.join()) fail(`${when} what plays is ${playing}`);
      };
      /** What the owner paused is still paused after a crash, beside a sound that goes on, and can be played. */
      const staysPaused = async (what, share, { pause, isPaused, play }) => {
        await inside(pause);
        await plays(`${what}, paused,`, 0);
        await inside(`{ const c = globalThis.other = new AudioContext(), o = c.createOscillator(), g = c.createGain(); g.gain.value = ${LOUD}; o.connect(g).connect(c.destination); o.start(); }`);
        await plays(`another sound beside ${what}`, share);
        await crash();
        await plays(`the other sound after the crash, beside ${what}`, share);
        if (!(await inside(isPaused))) fail(`${what} was paused and went on by the crash`);
        await inside("globalThis.other.close()");
        await inside(play);
        await plays(`${what}, played again,`, share);
      };

      await app.addProject();
      await app.newSession();
      await app.say("hello");
      await page.locator(".chat-row").getByText("ok", { exact: true }).waitFor();
      await part({ app, stage, main, web, volume, plays, crash, inside, staysPaused, goesOn, says });
    });
  } finally {
    forget(["asleep"]);
    web.close();
  }
};

const visit = (app, web, name) => app.visit(`http://127.0.0.1:${web.port}/${name}`, name);

async function own({ app, web, volume, plays, crash, inside, staysPaused, says }) {
  const { page } = app;
  await visit(app, web, "First");
  await plays("a file as it is", 1);
  await volume(50);
  await plays("a file", 0.5);
  await inside(`{
    const one = globalThis.one = document.querySelector("audio");
    one.playbackRate = 0.5;
    one.addEventListener("error", () => (globalThis.brokeAt ??= one.currentTime));
    one.addEventListener("playing", () => (globalThis.wentOnAt ??= one.currentTime));
  }`);
  await crash();
  const mended = Date.now();
  await plays("a file after the crash", 0.5);
  const { rate, from, to } = await inside("({ rate: one.playbackRate, from: globalThis.brokeAt, to: globalThis.wentOnAt })");
  if (rate !== 0.5) fail(`the file goes on at the speed ${rate}`);
  if (!(Math.abs(to - from) < 0.3)) fail(`the file broke at ${from} s and went on at ${to} s`);
  await sleep(Math.max(0, mended + MENDS_AGAIN - Date.now()));
  await staysPaused("a file", 0.5, { pause: "one.pause()", isPaused: "one.paused", play: "one.play()" });
  says("a file in a quieter tab goes on where it was after the sound process ended, and a paused one stays paused");

  await volume(100);
  const address = page.getByRole("combobox", { name: "Address" });
  await address.fill(`http://127.0.0.1:${web.port}/Second`);
  await address.press("Enter");
  await page.getByRole("tab", { name: "Second", selected: true }).waitFor();
  await plays("Web Audio", 1);
  await crash();
  await plays("Web Audio after the crash", 1);
  await staysPaused("Web Audio", 1, { pause: "c.suspend()", isPaused: `c.state === "suspended"`, play: "c.resume()" });
  says("so does Web Audio, in a tab at its full sound");
}

const LOOSE = ["loose", "open", "closed"];
/** In a frame of the same site. */
const NEAR = "near";

async function loose({ app, main, web, volume, plays, crash, inside, goesOn, says }) {
  // As the page itself, where the others are in a frame with a process of its own.
  await app.visit(`http://localhost:${web.port}/loose`, "Loose");
  await until("the players", 10_000, () => inside("globalThis.isReady"));
  await volume(50);
  await goesOn([...LOOSE, NEAR], 0.5, "before the crash");
  await crash();
  await goesOn([...LOOSE, NEAR], 0.5, "after the crash");
  await sleep(MENDS_AGAIN);
  await inside(`solo("open"), all.closed.pause()`);
  // Chromium's log may leave out a pause in the second before the crash.
  await sleep(1_500);
  await crash();
  await goesOn(["loose", "open", NEAR], 0.5, "after another crash");
  await inside("Object.values(all).forEach((one) => one.pause())");
  await app.visit(`http://localhost:${web.port}/near`, "Near");
  await until("the seeks", 20_000, () => inPage(main, "/near", "isReady()"));
  await plays("one in a shadow root", 1);
  await crash();
  await plays("one in a shadow root with a long past", 1);
  says("players outside the document or in a shadow root go on as well, and those paused beside them do not");
}

async function asleep({ app, stage, main, web, plays, crash, inside, goesOn, says }) {
  const ALL = [...LOOSE, "own", "web", NEAR];
  await visit(app, web, "Asleep");
  await until("the players", 10_000, () => inside("globalThis.isReady"));
  await goesOn(ALL, 1, "before it sleeps");
  await app.page.locator(".tab", { hasText: "Asleep" }).getByRole("button", { name: /^Mute / }).click();
  // The volume it rests on would hold the update up.
  await app.page.locator(".volume-card").waitFor();
  await app.page.mouse.move(700, 500, { steps: 6 });
  await app.page.locator(".volume-card").waitFor({ state: "hidden" });
  await plays("the muted page", 0);
  // Chromium takes every page Playwright holds for one in view, and lets none of those sleep.
  await app.browser.close();
  const pick = (isPage, what) =>
    main(
      (electron, isPage, what) =>
        electron.BrowserWindow.getAllWindows()[0].webContents.executeJavaScript(`void [...document.querySelectorAll(".tab")].find((one) => one.textContent.includes("Asleep") === ${isPage}).querySelector("${what}").click()`),
      isPage,
      what,
    );
  const ticks = async () => {
    const before = web.ticks();
    await sleep(1_000);
    return web.ticks() - before;
  };
  await pick(false, ".tab-label");
  await sleep(1_000);
  if ((await ticks()) === 0) fail("the page did nothing before it slept, so this proves nothing");
  await main(() => {
    const now = Date.now;
    Date.now = () => now() + 11 * 60_000;
  });
  await until("the sleep of the muted page", 15_000, async () => (await ticks()) === 0);
  await crash();
  // The interface takes an update in only while it is in view, as Playwright makes it.
  const browser = await chromium.connectOverCDP(`http://127.0.0.1:${app.port}`);
  stage(withProgram("asleep"));
  await until("the program that comes meanwhile", 30_000, () => main(() => globalThis.programIs === "asleep").catch(() => false), 100);
  if ((await ticks()) !== 0) fail("the update woke the page");
  await browser.close();
  await pick(true, ".tab-label");
  await pick(true, ".tab-speaker");
  await goesOn(ALL, 1, "once it is awake");
  says("a muted page that slept through the crash and an update of the window's program goes on with all it played once it wakes");
}

export const parts = { own: check(own), loose: check(loose), asleep: check(asleep) };
