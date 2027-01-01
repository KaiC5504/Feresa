// An update that changes the window's program, with its native module or without, goes into the window that runs: whatever is open
// goes on, and a program that fails gives its place back.

import { createHash, randomBytes } from "node:crypto";
import { readFileSync } from "node:fs";
import { createServer } from "node:http";
import { freePort, patient, running, sleep, until } from "../../e2e-lib.mjs";
import { fail, withApp } from "../app.mjs";
import { record, strangers } from "../frames.mjs";
import { inPage, press, reachMain } from "../main-process.mjs";
import { forget, installFor, withProgram } from "../staging.mjs";

const HOME = `<!doctype html><title>Home</title><body style="margin:0;background:rgb(10,200,30)"><input id=name><input id=keys><video id=v muted></video><canvas id=c></canvas>
<a id=slow href=/slow.bin>Slow</a><a id=fast href=/fast.bin>Fast</a><button id=place onclick="navigator.geolocation.getCurrentPosition(() => said = 'yes', (e) => said = 'no ' + e.code)">Where</button>
<button id=open onclick="popup = window.open('/sign-in','sign','width=400,height=300')">Open</button><div style="height:4000px"></div><script>
said = ""; born = Math.random(); heard = []; addEventListener("message", (event) => heard.push(event.data));
const paint = c.getContext("2d"); setInterval(() => paint.fillRect(Math.random() * 99, 0, 9, 9), 50); v.srcObject = c.captureStream(); v.play();
</script>`;
const PAGES = {
  "/": HOME,
  "/sign-in": `<!doctype html><title>Sign in</title><input id=password type=password><script>born = Math.random()</script>`,
  "/question": `<!doctype html><title>Asks</title><script>born = Math.random(); asked = undefined</script>`,
  "/claude": `<!doctype html><title>Claudes</title><button onclick="this.textContent = 'Pressed'">Press me</button><script>born = Math.random()</script>`,
};
const BIG = randomBytes(40 * 1024 * 1024);
const PARTED = BIG.subarray(0, 24 * 1024 * 1024);
/** Of a frame, as in the check of the interface. */
const STRANGE = 0.015;
const PACE = 2 * 1024 * 1024;

async function site() {
  const port = await freePort();
  const server = createServer(async ({ url, headers }, answer) => {
    if (!url.endsWith(".bin")) return answer.writeHead(200, { "content-type": "text/html" }).end(PAGES[url] ?? "");
    // Of the slow one no parts are to be had, so only Chromium can fetch it.
    const isParted = url === "/fast.bin";
    const [, from, to] = (isParted && /^bytes=(\d+)-(\d*)$/.exec(headers.range ?? "")) || [];
    const all = isParted ? PARTED : BIG;
    const part = from === undefined ? all : all.subarray(Number(from), to ? Number(to) + 1 : all.length);
    answer.writeHead(from === undefined ? 200 : 206, {
      "content-type": "application/octet-stream",
      "content-length": part.length,
      etag: '"one"',
      ...(isParted ? { "accept-ranges": "bytes" } : {}),
      ...(from === undefined ? {} : { "content-range": `bytes ${from}-${Number(from) + part.length - 1}/${all.length}` }),
    });
    for (let at = 0; at < part.length && !answer.destroyed; at += PACE / 20) {
      answer.write(part.subarray(at, at + PACE / 20));
      await sleep(50);
    }
    answer.end();
  });
  await new Promise((done) => server.listen(port, "127.0.0.1", done));
  return { address: `http://127.0.0.1:${port}`, close: () => (server.closeAllConnections(), server.close()) };
}

const hashOf = (bytes) => createHash("sha256").update(bytes).digest("hex");
const wraps = (work) => `{ const own = exports.start; exports.start = (...all) => { ${work} return own(...all); }; }`;

export default async function check(says) {
  const web = await site();
  const names = ["one", "unloadable", "unstartable", "late", "two"];
  try {
    await withApp(async (app) => {
      const { stage } = installFor(app);
      const main = await reachMain(app);
      await app.start();
      await app.addProject();
      const { page } = app;
      const { pid } = app.window;
      const home = `${web.address}/`;
      // Playwright says no to a page's question as long as nobody hears it.
      for (const context of app.browser.contexts()) context.on("dialog", () => {});
      const call = (name, args) => page.evaluate(([name, args]) => window.feresaShell.invoke(name, args), [name, args]);
      const tab = (name) => page.getByRole("tab", { name, exact: true });
      const stopped = () => page.locator(".composer-round[aria-label=Stop]").waitFor({ state: "hidden" });

      await app.newSession();
      await app.say(`use browser_open ${JSON.stringify({ url: `${web.address}/claude` })}\nuse browser_read {}`);
      await until("Claude's page", 30_000, () => inPage(main, "/claude", "document.title"));
      await stopped();
      await app.visit(`${web.address}/question`, "Asks");
      await inPage(main, "/question", "setTimeout(() => { asked = confirm('Sure?') }, 10); 0");
      await page.getByText("Sure?").waitFor();
      await app.visit(home, "Home");
      await press(main, home, "#name");
      await main((electron, at) => globalThis.pageAt(at).insertText("half a name"), home);
      const down = async (name) => (await call("browser_downloads")).find(({ url }) => url.endsWith(name));
      await press(main, home, "#fast");
      const { id: fast, path: fastFile } = await until("Feresa's own downloader", 15_000, async () => ((one) => one?.resumes === true && one)(await down("fast.bin")));
      await call("browser_download_act", { id: fast, action: "pause" });
      await until("its pause", 5_000, async () => (await down("fast.bin")).state === "paused");
      await press(main, home, "#slow");
      await press(main, home, "#place");
      const allow = page.getByRole("button", { name: "Allow", exact: true });
      await allow.waitFor();
      await press(main, home, "#open");
      await tab("Sign in").waitFor();
      await press(main, "/sign-in", "#password");
      await main(() => globalThis.pageAt("/sign-in").insertText("secret"));
      const signIn = () => inPage(main, "/sign-in", "({ born, typed: password.value })");
      const own = () => inPage(main, home, "({ born, typed: document.querySelector('#name').value, plays: !v.paused, at: v.currentTime })");
      const [signing, before] = [await signIn(), await own()];
      const claudes = await inPage(main, "/claude", "born");
      if (before.typed !== "half a name" || !before.plays || signing.typed !== "secret") fail(`the pages did not start as they should: ${JSON.stringify([before, signing])}`);
      const download = await until("the download", 10_000, async () => ((one) => one?.received > 0 && one)(await down("slow.bin")));

      const isSame = async () => {
        if (app.window.exitCode !== null || !running(pid)) fail("the window was replaced");
        const now = await own();
        for (const what of ["born", "typed", "plays"]) if (now[what] !== before[what]) fail(`the page's ${what} went from ${before[what]} to ${now[what]}`);
        await until("the video to go on", 5_000, async () => (await own()).at > now.at);
        if (JSON.stringify(await signIn()) !== JSON.stringify(signing)) fail("the sign-in window was not left as it was");
        if ((await inPage(main, "/claude", "born")) !== claudes) fail("Claude's page was loaded again");
      };
      const isOver = () => until("the update's end", 20_000, () => page.evaluate(() => globalThis.feresaInterface.swaps === undefined), 50);
      const goesTo = async (name) => {
        await until(`the program ${name}`, 60_000, () => main((electron, name) => globalThis.programIs === name, name), 50);
        await isOver();
      };

      // Keys that come at any moment of the change, and how long the program stood still.
      await main((electron, at) => {
        const typed = globalThis.pageAt(at);
        globalThis.keys = { sent: "", longest: 0, last: Date.now() };
        void typed.executeJavaScript("document.querySelector('#keys').focus()").then(() => {
          globalThis.keys.timer = setInterval(() => {
            const now = Date.now();
            keys.longest = Math.max(keys.longest, now - keys.last);
            keys.last = now;
            const key = String.fromCharCode(97 + (keys.sent.length % 26));
            keys.sent += key;
            typed.sendInputEvent({ type: "keyDown", keyCode: key });
            typed.sendInputEvent({ type: "char", keyCode: key });
            typed.sendInputEvent({ type: "keyUp", keyCode: key });
          }, 40);
        });
      }, home);
      // Its native module is the same file as that of the program that runs, as when only TypeScript changed.
      stage(withProgram("one", "", true), true);
      // The keys would hold back an update that goes in by itself, so it is asked for as from the tray.
      await until("the staged build", 90_000, async () => (await call("update_status")) !== null);
      await main(() => void (keys.longest = 0));
      await call("dev_tell", { event: "feresa://update-asked" });
      await goesTo("one");
      const { sent, longest } = await main(() => (clearInterval(keys.timer), { sent: keys.sent, longest: keys.longest }));
      await until("every key", 5_000, async () => (await inPage(main, home, "keys.value")) === sent).catch(async () => fail(`${sent} was typed and ${await inPage(main, home, "keys.value")} came`));
      await isSame();
      says(`with everything open the window takes in another program; it stood still for ${longest} ms at most and none of ${sent.length} keys was lost`);

      await inPage(main, "/sign-in", "opener.postMessage('signed in', '*')");
      if ((await inPage(main, home, "heard.join()")) !== "signed in") fail("the sign-in window lost the page that opened it");
      await tab("Home").click();
      // A question takes no click until it has stood still for a moment.
      await sleep(1_000);
      await allow.click();
      const said = await until("the answer to the page", 15_000, () => inPage(main, home, "said"));
      if (said === "no 1") fail("the owner's yes came as a no");
      const { address } = web;
      if (!(await call("browser_permissions", { site: address })).some(({ permission, allowed }) => permission === "location" && allowed)) fail("the owner's yes was not kept");
      await tab("Asks").click();
      await page.getByText("Sure?").waitFor();
      await page.getByRole("button", { name: "OK", exact: true }).click();
      await until("the page's yes", 5_000, () => inPage(main, "/question", "asked === true"));
      says("what two pages asked before is answered after it");

      await app.page.getByRole("tab").first().click();
      await app.say('use browser_act {"action":"click","at":"e1"}');
      await until("Claude's click", 20_000, () => inPage(main, "/claude", "document.querySelector('button').textContent === 'Pressed'"));
      await stopped();
      says("Claude goes on in the page it had, by the names it knew");

      const now = await down("slow.bin");
      if (now === undefined || now.received <= download.received) fail(`the download is at ${JSON.stringify(now)}`);

      const broken = {
        unloadable: 'throw new Error("It does not load.");',
        unstartable: 'exports.start = () => { throw new Error("It does not start."); };',
        late: wraps('setTimeout(() => { throw new Error("It fails a little later."); }, 400);'),
      };
      for (const [name, line] of Object.entries(broken)) {
        stage(withProgram(name, line));
        await page.getByText("Feresa went back to the version before", { exact: false }).waitFor({ timeout: patient(60_000) });
        await isOver();
        if ((await main(() => globalThis.programIs)) !== "one") fail(`${name} is in place`);
        await isSame();
        await page.getByRole("button", { name: "Dismiss" }).first().click();
      }
      says("one that does not load, does not start or fails 400 ms later gives its place back, and every page is as it was");

      const file = await until("the whole download", 60_000, async () => {
        const left = await down("slow.bin");
        return left === undefined && download.path;
      });
      if (hashOf(readFileSync(file)) !== hashOf(BIG)) fail("the download is not what was sent");
      says("a download goes on through all of it to the same bytes");

      const stop = await record(page);
      stage(withProgram("two", "", true));
      await goesTo("two");
      await sleep(1_000);
      const frames = await stop();
      const worst = Math.max(...(await strangers(frames)));
      if (frames.length < 3) fail(`only ${frames.length} pictures were taken`);
      if (worst > STRANGE) fail(`${worst * 100} % of a picture was neither what was there before nor what is now`);
      await isSame();
      says(`none of ${frames.length} pictures of it shows anything else`);

      // By now the module of a program from before has nothing left to do, and the list is another one's.
      await call("browser_download_act", { id: fast, action: "resume" });
      await until("the paused download", 30_000, async () => (await down("fast.bin")) === undefined);
      if (hashOf(readFileSync(fastFile)) !== hashOf(PARTED)) fail("the paused download is not what was sent");
      says("one that was paused before goes on in the program that came last");
    });
  } finally {
    web.close();
    forget(names);
  }
}
