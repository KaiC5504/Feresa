// Chromium's sound process ending by itself: what plays is heard again at its volume, without the owner's doing.

import { sleep, until } from "../../e2e-lib.mjs";
import { fail, withApp } from "../app.mjs";
import { reachMain } from "../main-process.mjs";
import { LOUD, loudness, site } from "../sound.mjs";

const NAME = "audio.mojom.AudioService";
/** A sound that breaks again sooner is left alone. */
const MENDS_AGAIN = 11_000;

const check = (part) => async (says) => {
  const web = await site();
  try {
    await withApp(async (app) => {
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
      await part({ app, main, web, volume, plays, crash, inside, staysPaused, goesOn, says });
    });
  } finally {
    web.close();
  }
};

const visit = (app, web, name) => app.visit(`http://127.0.0.1:${web.port}/${name}`, name);

async function own({ app, web, volume, plays, crash, inside, staysPaused, says }) {
  const { page } = app;
  await visit(app, web, "First");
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

async function loose({ app, web, volume, crash, inside, goesOn, says }) {
  await visit(app, web, "Loose");
  await volume(50);
  await until("the players", 10_000, () => inside("globalThis.isReady"));
  await goesOn(LOOSE, 0.5, "before the crash");
  await crash();
  await goesOn(LOOSE, 0.5, "after the crash");
  // Their players from before the first crash are in Chromium's log as well.
  await sleep(MENDS_AGAIN);
  await inside(`solo("open"), all.closed.pause()`);
  await crash();
  await goesOn(["loose", "open"], 0.5, "after another crash");
  says("players outside the document or in a shadow root go on as well, and those paused beside them do not");
}

async function asleep({ app, main, web, plays, crash, inside, goesOn, says }) {
  const ALL = [...LOOSE, "own", "web"];
  await visit(app, web, "Asleep");
  await until("the players", 10_000, () => inside("globalThis.isReady"));
  await goesOn(ALL, 1, "before it sleeps");
  await app.page.locator(".tab", { hasText: "Asleep" }).getByRole("button", { name: /^Mute / }).click();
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
  // Longer than what a page awake is given to go on by itself.
  await sleep(2_000);
  await pick(true, ".tab-label");
  await pick(true, ".tab-speaker");
  await goesOn(ALL, 1, "once it is awake");
  says("a muted page that slept through the crash goes on with all it played once it wakes");
}

export const parts = { own: check(own), loose: check(loose), asleep: check(asleep) };
