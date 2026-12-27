// A page muted or made quieter from its tab, measured where Windows plays it, and what it is remembered through.

import { createServer } from "node:http";
import { freePort, ps, sleep, until } from "../../e2e-lib.mjs";
import { fail, tree, withApp } from "../app.mjs";
import { inPage, reachMain } from "../main-process.mjs";
import { forget, installFor, withInterface, withProgram } from "../staging.mjs";

/** At -60 dB nobody hears it, and Windows still measures it. */
const LOUD = 0.001;
const COM = `using System; using System.Collections.Generic; using System.Runtime.InteropServices;
[ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")] class Devices {}
[ComImport, InterfaceType(1), Guid("A95664D2-9614-4F35-A746-DE8DB63617E6")] interface IDevices { int a(); [PreserveSig] int Default(int flow, int role, out IDevice device); }
[ComImport, InterfaceType(1), Guid("D666063F-1587-4E43-81F1-B948E807363F")] interface IDevice { [PreserveSig] int Activate(ref Guid of, int context, IntPtr with, [MarshalAs(UnmanagedType.IUnknown)] out object made); }
[ComImport, InterfaceType(1), Guid("77AA99A0-1BD6-484F-8BC7-2C654C9A9B6F")] interface IManager { int a(); int b(); [PreserveSig] int All(out ISessions all); }
[ComImport, InterfaceType(1), Guid("E2F5BB11-0570-40CA-ACDD-3AA01277DEE8")] interface ISessions { [PreserveSig] int Count(out int count); [PreserveSig] int At(int i, out ISession one); }
[ComImport, InterfaceType(1), Guid("BFB7FF88-7239-4FC9-8FA2-07C950BE9C6D")] interface ISession { int a(); int b(); int c(); int d(); int e(); int f(); int g(); int h(); int i(); int j(); int k(); [PreserveSig] int Process(out int pid); }
[ComImport, InterfaceType(1), Guid("C02216F6-8C67-4B5B-9D00-D008E73E0064")] interface IMeter { [PreserveSig] int Peak(out float peak); }
public static class Meter { public static float Of(int[] pids) {
  IDevice device; ((IDevices)(object)new Devices()).Default(0, 1, out device); if (device == null) return -1;
  var id = new Guid("77AA99A0-1BD6-484F-8BC7-2C654C9A9B6F"); object manager; device.Activate(ref id, 23, IntPtr.Zero, out manager);
  ISessions all; ((IManager)manager).All(out all); int count; all.Count(out count); float loudest = 0;
  for (int i = 0; i < count; i++) { ISession one; all.At(i, out one); int pid; one.Process(out pid); if (Array.IndexOf(pids, pid) < 0) continue; float peak; ((IMeter)one).Peak(out peak); loudest = Math.Max(loudest, peak); }
  return loudest; } }`;

/** The loudest of what this window sends to the speakers, over half a second. */
function loudness(app) {
  const pids = tree(app.window.pid).map(({ pid }) => pid).join(",");
  const told = ps(`Add-Type -TypeDefinition @'\n${COM}\n'@\n$most = 0.0; 1..12 | ForEach-Object { $most = [Math]::Max($most, [Meter]::Of(@(${pids}))); Start-Sleep -Milliseconds 40 }; $most.ToString([Globalization.CultureInfo]::InvariantCulture)`);
  if (Number(told) < 0) fail("this computer has nothing to play sound on");
  return Number(told);
}

/** The first page plays a file and the others Web Audio, each in a frame of another site, which no volume of the page itself would reach. */
async function site() {
  const port = await freePort();
  const tone = `<!doctype html><script>const c = new AudioContext(), o = c.createOscillator(), g = c.createGain(); g.gain.value = ${LOUD}; o.connect(g).connect(c.destination); o.start()</script>`;
  const length = 8000 * 10;
  const file = Buffer.alloc(44 + length * 2);
  file.write("RIFF"), file.writeUInt32LE(36 + length * 2, 4), file.write("WAVEfmt ", 8), file.writeUInt32LE(16, 16), file.writeUInt16LE(1, 20), file.writeUInt16LE(1, 22);
  file.writeUInt32LE(8000, 24), file.writeUInt32LE(16000, 28), file.writeUInt16LE(2, 32), file.writeUInt16LE(16, 34), file.write("data", 36), file.writeUInt32LE(length * 2, 40);
  for (let i = 0; i < length; i++) file.writeInt16LE(Math.round(LOUD * 32767 * Math.sin(i / 3)), 44 + i * 2);
  let ticks = 0;
  const server = createServer(({ url }, answer) => {
    const name = url.slice(1);
    if (name === "file.wav") return answer.writeHead(200, { "content-type": "audio/wav", "content-length": file.length }).end(file);
    if (name === "tick") return ticks++, answer.end();
    if (name === "file") return answer.writeHead(200, { "content-type": "text/html" }).end(`<!doctype html><audio autoplay loop src="/file.wav"></audio><script>setInterval(() => fetch("/tick"), 200)</script>`);
    answer.writeHead(200, { "content-type": "text/html" }).end(name === "tone" ? tone : `<!doctype html><title>${name}</title><iframe allow=autoplay src="http://localhost:${port}/${name === "First" ? "file" : "tone"}"></iframe>`);
  });
  await new Promise((done) => server.listen(port, "127.0.0.1", done));
  return { port, ticks: () => ticks, close: () => (server.closeAllConnections(), server.close()) };
}

export default async function check(says) {
  const web = await site();
  try {
    await withApp(async (app) => {
      const { stage } = installFor(app);
      let main = await reachMain(app);
      app.isMute = false;
      await app.start();
      const { page } = app;
      const at = (name, host = "127.0.0.1") => `http://${host}:${web.port}/${name}`;
      const plays = async (what, share) => {
        let last;
        await until(`${what} at ${share * 100} %`, 15_000, () => Math.abs((last = loudness(app)) / LOUD - share) < 0.06, 100).catch((error) => fail(`${error.message}, but ${(last / LOUD) * 100} %`));
      };
      const listen = () => app.page.evaluate(() => window.feresaShell.listen("feresa://browser/state", (one) => ((window.told ??= {})[one.title] = one)));
      const holds = (title) => app.page.evaluate((title) => window.told[title]?.holds ?? "none", title);
      const speaker = (name) => app.page.locator(".tab", { hasText: name }).getByRole("button", { name: /^(Mute|Unmute) / });
      const card = () => app.page.locator(".volume-card");
      const volume = async (to) => {
        await app.page.getByRole("button", { name: "Browser menu" }).click();
        await app.page.getByRole("menu", { name: "Browser menu" }).getByRole("slider", { name: "Volume" }).fill(String(to));
        await app.page.keyboard.press("Escape");
      };
      await app.addProject();
      await app.newSession();
      await app.say("hello");
      await page.locator(".chat-row").getByText("ok", { exact: true }).waitFor();
      await listen();

      await app.visit(at("First"), "First");
      await plays("a page left as it is", 1);
      await until("the hold of a page that plays", 5_000, async () => (await holds("First")) === "playing");
      await speaker("First").click();
      await plays("a muted page", 0);
      if ((await holds("First")) !== "none") fail("a muted page holds an update back");
      await page.mouse.move(700, 500);
      await app.visit(at("Second"), "Second");
      await plays("another tab beside the muted one", 1);
      says("a tab's speaker mutes that tab alone, and an update does not wait for it");

      await volume(50);
      await plays("a frame of another site", 0.5);
      if ((await holds("Second")) !== "playing") fail("a quieter page does not hold an update back");
      await main((electron, at) => globalThis.pageAt(at).reload(), "/Second");
      await sleep(1_000);
      await plays("the page reloaded", 0.5);
      const address = page.getByRole("combobox", { name: "Address" });
      await address.fill(at("Third", "localhost"));
      await address.press("Enter");
      await page.getByRole("tab", { name: "Third", selected: true }).waitFor();
      await plays("another site in the same tab", 0.5);
      says("a tab made quieter stays so through a reload and on another site");

      await speaker("Third").hover();
      await card().waitFor();
      const over = await card().boundingBox();
      const below = await page.locator(".web-page.is-front").boundingBox();
      await page.mouse.move(over.x + over.width / 2, over.y + over.height / 2, { steps: 6 });
      await sleep(600);
      if (!(await card().isVisible())) fail("the volume went away under the pointer");
      const slider = await card().getByRole("slider").boundingBox();
      await page.mouse.move(slider.x + slider.width / 2, slider.y + slider.height / 2);
      await page.mouse.down();
      await page.mouse.move(slider.x + slider.width / 4, below.y + 200, { steps: 6 });
      await sleep(600);
      if (!(await card().isVisible())) fail("the volume went away while it was dragged");
      await page.mouse.up();
      await card().waitFor({ state: "hidden", timeout: 3_000 });
      await plays("the slider dragged to a quarter", 0.25);
      await speaker("Third").hover();
      await card().waitFor();
      // Straight onto the page, over nothing of Feresa's own, and there it moves on.
      await page.mouse.move(below.x + below.width / 2, below.y + below.height / 2);
      await page.mouse.move(below.x + below.width / 2 + 20, below.y + below.height / 2);
      await card().waitFor({ state: "hidden", timeout: 3_000 });
      says("resting on the speaker shows the volume, which goes once the pointer is over the page");

      stage(withInterface("one", `globalThis.interfaceIs = "one";`));
      await until("the interface one", 40_000, () => page.evaluate(() => globalThis.interfaceIs === "one"), 50);
      await until("the update's end", 20_000, () => page.evaluate(() => globalThis.feresaInterface.swaps === undefined), 50);
      await plays("the page after an update around it", 0.25);
      await volume(75);
      await plays("the volume set by the new interface", 0.75);
      stage(withProgram("two"));
      await until("the program two", 40_000, () => main(() => globalThis.programIs === "two").catch(() => false), 100);
      await until("the program's update to end", 20_000, () => page.evaluate(() => globalThis.feresaInterface.swaps === undefined), 50);
      await plays("the page after an update of the window's program", 0.75);
      says("updates of the interface and of the window's program leave the sound alone, and it can still be changed");

      const restart = async () => {
        await main((electron) => electron.session.defaultSession.flushStorageData());
        await sleep(1_000);
        await app.closeWindow();
        // It reaches one run of the program only.
        delete app.spawn;
        main = await reachMain(app);
        await app.start();
        await app.page.getByRole("tab", { name: /Third/, selected: true }).waitFor();
      };
      await speaker("Third").click();
      await plays("the tab muted", 0);
      await restart();
      await speaker("Third").waitFor();
      await sleep(2_000);
      await plays("the muted tab after a restart", 0);
      await speaker("Third").click();
      await plays("its volume, unmuted", 0.75);
      await restart();
      await plays("the quieter tab after a restart", 0.75);
      says("a restart keeps the mute and the volume");

      await app.page.locator(".tab", { hasText: "First" }).getByRole("tab").click();
      await until("the muted page", 10_000, async () => web.ticks() > 0);
      // Chromium takes every page Playwright holds for one in view, and lets none of those sleep.
      await app.browser.close();
      const inFace = (script) => main((electron, script) => electron.BrowserWindow.getAllWindows()[0].webContents.executeJavaScript(`void (${script})`), script);
      const pick = (name, what) => inFace(`[...document.querySelectorAll(".tab")].find((one) => one.textContent.includes("${name}")).querySelector("${what}").click()`);
      const later = () =>
        main(() => {
          const now = Date.now;
          Date.now = () => now() + 11 * 60_000;
        });
      const ticksIn = async (ms) => {
        const before = web.ticks();
        await sleep(ms);
        return web.ticks() - before;
      };
      await later();
      await sleep(6_000);
      await plays("a quieter page out of view, which stays awake", 0.75);
      await pick("Third", ".tab-label");
      await sleep(3_000);
      if ((await ticksIn(1_000)) === 0) fail("the muted page did nothing before it slept, so this proves nothing");
      await later();
      await until("the sleep of the muted page", 15_000, async () => (await ticksIn(1_000)) === 0);
      await pick("First", ".tab-speaker");
      await pick("Third", ".tab-speaker");
      await plays("a page that slept, unmuted from its tab", 1);
      says("a muted page sleeps out of view and a quieter one does not, and unmuting wakes it where it was");
    });
  } finally {
    forget(["one", "two"]);
    web.close();
  }
}
