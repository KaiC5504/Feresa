// The owner's page tabs: what they open, ask and say, how they are found, sleep and fail, and what a local one may read.

import { createServer } from "node:http";
import { closeSync, mkdirSync, openSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { freePort, patient, ps, sleep, until } from "../../e2e-lib.mjs";
import { fail, target, withApp } from "../app.mjs";
import { inPage, key, press, reachMain } from "../main-process.mjs";

const HOME = `<!doctype html><title>Home</title><style>button,a,input{display:block;margin:6px;font:16px sans-serif}</style>
<button id=open onclick="heard=[]; popup = window.open('/popup','sign','width=400,height=300')">Open</button>
<a id=link target=_blank href="/linked">Link</a>
<a id=clock target=_blank href="/clock">Clock</a>
<button id=place onclick="navigator.geolocation.getCurrentPosition(()=>said='yes',e=>said='no '+e.code)">Where</button>
<a id=mail href="mailto:a@example.com">Mail</a>
<button id=full onclick="document.documentElement.requestFullscreen()">Full</button>
<input id=name>
<button id=moves onclick="window.open('/moves','moves','width=400,height=300')">Moves</button>
<p>kite kite kite</p><div style="height:4000px"></div>
<script>heard=[]; said=''; addEventListener('message', e => heard.push(e.data)); before = Notification.permission</script>`;

async function site() {
  let ticks = 0;
  let port;
  const told = [];
  const icon = { asked: 0, sent: 0, open: 0 };
  const server = createServer((request, response) => {
    const { pathname } = new URL(request.url, "http://x");
    if (pathname === "/tick") ticks++;
    if (pathname === "/icon") {
      icon.asked++;
      icon.open++;
      response.writeHead(200, { "content-type": "image/png" });
      const more = setInterval(() => (response.write(Buffer.alloc(50_000)), (icon.sent += 50_000)), 5);
      return response.on("close", () => (clearInterval(more), icon.open--));
    }
    if (pathname === "/told") {
      const names = (request.headers.cookie ?? "").split("; ").map((one) => one.split("=")[0]);
      told.push(`${request.method} ${names.sort().join(" ")}`.trim());
    }
    if (pathname === "/cookies") response.setHeader("set-cookie", ["strict=1; SameSite=Strict", "lax=1; SameSite=Lax"]);
    if (pathname === "/locked" && !request.headers.authorization) return response.writeHead(401, { "www-authenticate": 'Basic realm="Kites"' }).end();
    const pages = {
      "/": HOME,
      "/popup": "<!doctype html><title>Popup</title><button id=x onclick=\"document.title='Tapped'\">Tap</button><script>opener.postMessage('from '+(opener!==null),'*')</script>",
      "/linked": "<!doctype html><title>Linked</title><script>kept = String(window.opener)</script>",
      "/asks": `<!doctype html><title>Asks</title><button id=ask onclick="said = prompt('Name?', 'kite')">Ask</button><script>said = 0; heard = []; onmessage = ({ data }) => heard.push(data)</script>
        <iframe src="/asks-in"></iframe><iframe sandbox="allow-scripts" src="/asks-in"></iframe><iframe src="http://localhost:${port}/asks-in"></iframe>`,
      "/asks-in": "<!doctype html><script>onmessage = () => { let said; try { said = prompt('Inner?') } catch (error) { said = String(error) } parent.postMessage(said, '*') }</script>",
      "/prints": "<!doctype html><title>Prints</title><button id=b>b</button><script>onbeforeprint = () => { for (const end = Date.now() + 18000; Date.now() < end; ); }</script>",
      "/sister": `<!doctype html><title>Sister</title><a id=tab target=_blank href="http://b.site.localhost:${port}/told">tab</a><br><a id=here href="http://b.site.localhost:${port}/told">here</a>`,
      "/sounds": `<!doctype html><title>Sounds</title><canvas id=c></canvas><video id=v muted></video><script>
        const tone = () => {
          const length = 8000 * 60, all = new DataView(new ArrayBuffer(44 + length * 2));
          const words = (at, text) => [...text].forEach((one, i) => all.setUint8(at + i, one.charCodeAt(0)));
          words(0, "RIFF"), all.setUint32(4, 36 + length * 2, true), words(8, "WAVEfmt "), all.setUint32(16, 16, true), all.setUint16(20, 1, true), all.setUint16(22, 1, true);
          all.setUint32(24, 8000, true), all.setUint32(28, 16000, true), all.setUint16(32, 2, true), all.setUint16(34, 16, true), words(36, "data"), all.setUint32(40, length * 2, true);
          // At -60 dB nobody would hear it, and Chromium still counts it as sound.
          for (let i = 0; i < length; i++) all.setInt16(44 + i * 2, 33 * Math.sin(i / 3), true);
          return new Audio(URL.createObjectURL(new Blob([all], { type: "audio/wav" })));
        };
        const sound = tone();
        const paint = c.getContext("2d");
        setInterval(() => paint.fillRect(Math.random() * 99, 0, 9, 9), 50);
        v.srcObject = c.captureStream();
      </script>`,
      "/cookies": `<!doctype html><title>Cookies</title><a id=own target=_blank href="/told">own</a>`,
      "/told": "<!doctype html><title>Told</title>",
      "/hostile": `<!doctype html><title>Hostile</title><a id=a target=_blank href="http://127.0.0.1:${port}/told">a</a>
        <button id=w onclick="window.open('http://127.0.0.1:${port}/told','_blank','noopener')">w</button>
        <form method=post target=_blank action="http://127.0.0.1:${port}/told"><button id=p name=q value=1>p</button></form>`,
      "/icons": "<!doctype html><title>Icons</title><link rel=icon href=/icon><script>let n = 0; setInterval(() => document.querySelector('link').href = '/icon?' + ++n, 30)</script>",
      "/moves": "<!doctype html><title>Moves</title><style>html,body{height:100%;-webkit-app-region:drag}</style>",
      "/clock": "<!doctype html><title>Clock</title><button onclick=\"document.title='Tapped'\">Tap</button><script>setInterval(() => fetch('/tick'), 200)</script>",
      "/locked": `<!doctype html><title>Unlocked ${Buffer.from((request.headers.authorization ?? "").slice(6), "base64")}</title>`,
      "/unsaved": "<!doctype html><title>Unsaved</title><input id=t><input id=p type=password><script>onbeforeunload = e => e.preventDefault()</script>",
      "/grabs": "<!doctype html><title>Grabs</title><input id=t autofocus><script>setTimeout(()=>{window.focus();t.focus()},200)</script>",
    };
    if (pathname === "/asks") response.setHeader("content-security-policy", "default-src 'none'; script-src 'unsafe-inline'; frame-src *");
    response.writeHead(pages[pathname] ? 200 : 404, { "content-type": "text/html" }).end(pages[pathname] ?? "");
  });
  port = await freePort();
  await new Promise((done) => server.listen(port, "127.0.0.1", done));
  return { address: `http://127.0.0.1:${port}`, ticks: () => ticks, told, icon, close: () => (server.closeAllConnections(), server.close()) };
}

export default async function check(says) {
  const web = await site();
  try {
    await withApp(async (app) => {
      const main = await reachMain(app);
      await app.start();
      const { page } = app;
      // Playwright says no to a page's question as long as nobody hears it.
      for (const context of app.browser.contexts()) context.on("dialog", () => {});
      const is = (what, got, wanted) => JSON.stringify(got) === JSON.stringify(wanted) || fail(`${what}: ${JSON.stringify(got)} and not ${JSON.stringify(wanted)}`);
      const call = (name, args) => page.evaluate(([name, args]) => window.feresaShell.invoke(name, args), [name, args]);
      const state = (part) => page.evaluate((part) => ((all) => all.find(({ url }) => url === part) ?? all.find(({ url }) => url.includes(part)))(Object.values(window.told)), part);
      const when = (what, test) => until(what, 8_000, test, 60);
      const tab = (name, selected) => page.getByRole("tab", { name, ...(selected === undefined ? {} : { selected }) });
      // A question takes no click until it has stood still for a moment.
      const answer = async (name) => {
        await notes.getByRole("button", { name, exact: true }).waitFor();
        await sleep(1_000);
        await notes.getByRole("button", { name, exact: true }).click();
      };
      const box = page.locator(".web-page.is-front .page-box");
      const notes = page.locator(".page-notes");
      /** What Windows is told of points of the window: 1 is a part to click, 2 one that moves the window. */
      const hits = async (points) => {
        const [window, scale] = await main((electron) => {
          const [window] = electron.BrowserWindow.getAllWindows();
          return [window.getNativeWindowHandle().readUInt32LE(), electron.screen.getDisplayMatching(window.getBounds()).scaleFactor];
        });
        const own = `[DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr w, uint m, IntPtr a, IntPtr b);
          [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr w, int[] r);
          [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr c);`;
        const places = points.map(([x, y]) => `@(${Math.round(x * scale)}, ${Math.round(y * scale)})`).join(", ");
        return ps(`Add-Type -Name W -Namespace U -MemberDefinition '${own}'
          [void][U.W]::SetThreadDpiAwarenessContext([IntPtr](-4)); $r = [int[]]::new(4); [void][U.W]::GetWindowRect([IntPtr]${window}, $r)
          foreach ($p in @(${places}, $null)) { if ($p) { [U.W]::SendMessage([IntPtr]${window}, 0x84, [IntPtr]0, [IntPtr][int64]((($r[1] + $p[1]) -band 0xffff) * 65536 + (($r[0] + $p[0]) -band 0xffff))) } }`)
          .split(/\s+/)
          .map(Number);
      };
      const middle = ({ x, y, width, height }) => [x + width / 2, y + height / 2];
      const loaded = (part) => when(`${part} loaded`, () => inPage(main, part, "document.readyState === 'complete'").catch(() => false));
      // The tab has the name of a page in its history at once, and Chromium drops every press until the page has painted.
      const painted = (part) => when(`${part} painted`, () => inPage(main, part, "performance.getEntriesByType('paint').length > 0"));
      await page.evaluate(() => {
        window.told = {};
        window.presses = 0;
        window.feresaShell.listen("feresa://browser/pressed", () => window.presses++);
        window.keys = [];
        window.feresaShell.listen("feresa://browser/state", (one) => (window.told[one.id] = one));
        window.feresaShell.listen("feresa://browser/closed", (id) => delete window.told[id]);
        window.feresaShell.listen("feresa://browser/key", ({ code }) => window.keys.push(code));
      });
      await main((electron) => {
        globalThis.seen = { opened: [], menus: [], printed: 0 };
        electron.shell.openExternal = async (address) => void seen.opened.push(address);
        electron.Menu.prototype.popup = function () {
          seen.menus.push(this.items.map(({ label }) => label).filter(Boolean));
          seen.menu = this;
        };
      });
      await app.addProject();
      await app.newSession();
      await app.say("hello");
      await page.locator(".chat-row").getByText("ok", { exact: true }).waitFor();
      await page.getByRole("button", { name: "Stop", exact: true }).waitFor({ state: "hidden" });
      await sleep(500);
      await app.visit(web.address, "Home");
      const home = `${web.address}/`;

      const agent = await inPage(main, home, "[navigator.userAgent, navigator.userAgentData.brands.map(b => b.brand + b.version).join(), typeof require, typeof process, before].join('|')");
      if (/electron|feresa/i.test(agent) || !/Chrome\/(\d+)\.0\.0\.0 .*Chromium\1/.test(agent)) fail(`it calls itself ${agent}`);
      is("what a page has", agent.split("|").slice(2), ["undefined", "undefined", "default"]);
      says("a page has no Node, no word of Electron in its name, and may still ask for notifications");

      const named = await main(async (electron) => {
        const pages = electron.session.fromPartition("persist:pages");
        const sent = {};
        pages.webRequest.onSendHeaders(({ url, requestHeaders }) => (sent[new URL(url).host] = requestHeaders["User-Agent"]));
        await Promise.all(["accounts.google.com", "www.google.com"].map((host) => pages.fetch(`https://${host}/robots.txt`)));
        pages.webRequest.onSendHeaders(null);
        return sent;
      });
      if (!/ Electron\/[\d.]+ Safari/.test(named["accounts.google.com"]) || !/Chrome/.test(named["www.google.com"]) || /electron/i.test(named["www.google.com"])) fail(`it named itself ${JSON.stringify(named)}`);
      says("only Google's sign-in is told that this is Electron");

      await press(main, home, "#open");
      await tab("Popup", true).waitFor();
      await when("the pop-up's message", () => inPage(main, home, "heard.length === 1 && popup.closed === false"));
      const views = () => main((electron) => electron.BrowserWindow.getAllWindows()[0].contentView.children.filter((one) => one.children.length && one.getVisible()).map((one) => one.getBounds()));
      const [whole] = await when("the pop-up's view", async () => ((all) => all.length === 1 && all)(await views()));
      const exit = page.getByRole("button", { name: "Exit full screen" });
      await page.getByRole("button", { name: "Full screen", exact: true }).click();
      await page.mouse.move(400, 400);
      await when("the pop-up over all of the window", async () => (await views())[0].width > whole.width);
      // Longer than the way out shows over a page that lets the pointer through.
      await sleep(4_000);
      const way = await exit.boundingBox();
      is("the way out over a pop-up", way.y, 12);
      const [under] = await views();
      if (under.y < way.y + way.height) fail(`the pop-up lies over the way out: ${JSON.stringify([under, way])}`);
      await exit.click();
      await when("the pop-up back in its tab", async () => JSON.stringify((await views())[0]) === JSON.stringify(whole));
      await page.getByRole("button", { name: "Browser menu" }).click();
      const menu = await page.getByRole("menu", { name: "Browser menu" }).boundingBox();
      const apart = (a, b) => a.x + a.width <= b.x + 1 || b.x + b.width <= a.x + 1 || a.y + a.height <= b.y + 1 || b.y + b.height <= a.y + 1;
      await when("the pop-up to give way to the menu", async () => (await views()).every((one) => apart(one, menu)));
      if (apart(whole, menu)) fail("the menu never lay over the pop-up, so this proves nothing");
      await page.screenshot({ path: join(target, "popup-menu.png") });
      await page.keyboard.press("Escape");
      await when("the pop-up's whole view", async () => JSON.stringify((await views())[0]) === JSON.stringify(whole));
      await page.getByRole("tab").first().click();
      const { id: popup } = await state("/popup");
      const { text } = await call("browser_use", { id: popup, task: { tool: "open", url: "" } });
      await page.evaluate(() => (window.presses = 0));
      await call("browser_use", { id: popup, task: { tool: "act", action: "click", at: /\[(e\d+) button "Tap"/.exec(text)?.[1] ?? fail(`no button in ${text}`) } });
      await tab("Tapped", false).waitFor();
      is("the owner's presses in Claude's click", await page.evaluate(() => window.presses), 0);
      await page.evaluate(() => (window.presses = 0));
      await press(main, "/popup", "#x");
      await when("a press of the owner's own", () => page.evaluate(() => window.presses === 1));
      says("Claude clicks in a sign-in window that is out of view, and that is no press of the owner's");
      await inPage(main, "/popup", "setTimeout(() => window.close(), 50); 0");
      await tab("Tapped").waitFor({ state: "detached" });
      await when("its opener to see it closed", () => inPage(main, home, "popup.closed"));
      says("a sign-in window keeps its opener, gives way to a menu, and closes itself with its tab");

      await tab("Home").click();
      await press(main, home, "#moves");
      await tab("Moves", true).waitFor();
      await loaded("/moves");
      await sleep(500);
      const moves = (await views())[0];
      is("a pop-up that says it moves the window", await hits([middle(moves)]), [1]);
      await inPage(main, "/moves", "setTimeout(() => window.close(), 50); 0");
      await tab("Moves").waitFor({ state: "detached" });
      says("no page moves Feresa's window");

      await sleep(1_100);
      await inPage(main, home, "window.open('/popup'); 0");
      await page.getByText("127.0.0.1 tried to open a page.").first().waitFor();
      if ((await tab("Popup").count()) !== 0) fail("a script opened a page by itself");
      await tab("Home").click();
      await press(main, home, "#link", { modifiers: ["control"] });
      await tab("Linked", false).waitFor();
      is("the tab in front", await tab("Home", true).count(), 1);
      is("a link's opener", await when("the linked page", () => inPage(main, "/linked", "kept")), "null");
      await press(main, home, "#link");
      await tab("Linked", true).waitFor();
      await tab("Home").click();
      says("a script cannot open pages by itself; a link opens one without an opener, behind with Ctrl");

      await press(main, home, "#place");
      await notes.getByRole("button", { name: "Allow", exact: true }).waitFor();
      await page.screenshot({ path: join(target, "ask.png") });
      await answer("Block");
      await when("the page's no", () => inPage(main, home, "said === 'no 1'"));
      is("the kept no", JSON.parse(readFileSync(join(app.layout.dataDir, "browser", "permissions.json"))), { [web.address]: { location: false } });
      is("what the site list says", await call("browser_permissions", { site: web.address }), [{ allowed: false, permission: "location" }]);
      await press(main, home, "#mail");
      await answer("Allow");
      await when("the mail program", () => main(() => seen.opened[0] === "mailto:a@example.com"));
      says("location asks and is remembered for the site; another program starts only after a yes");

      await inPage(main, home, "setTimeout(() => { asked = confirm('Sure?') }, 10); 0");
      await box.getByText("Sure?").waitFor();
      await page.screenshot({ path: join(target, "confirm.png") });
      await box.getByRole("button", { name: "OK" }).click();
      await when("the page's yes", () => inPage(main, home, "asked === true"));
      const go = async (address) => {
        const typed = page.getByRole("combobox", { name: "Address" });
        await typed.fill(address);
        await typed.press("Enter");
      };
      await go(`${web.address}/locked`);
      await box.getByLabel("User name").fill("ada");
      await box.getByLabel("Password").fill("pw");
      await box.getByRole("button", { name: "Sign in" }).click();
      await tab("Unlocked ada:pw", true).waitFor();
      await go(`${web.address}/unsaved`);
      await tab("Unsaved", true).waitFor();
      await press(main, "/unsaved", "#t");
      await main((electron, part) => pageAt(part).insertText("words"), "/unsaved");
      await press(main, "/unsaved", "#p");
      await main((electron, part) => pageAt(part).insertText("secret"), "/unsaved");
      await when("the word that it holds a password", async () => (await state("/unsaved"))?.holds === "typed");
      await inPage(main, "/unsaved", "p.value = ''; 0");
      await when("the word that its other text can be carried", async () => (await state("/unsaved"))?.holds === undefined);
      await go(home);
      await box.getByText("Leave this page?").waitFor();
      await box.getByRole("button", { name: "Stay" }).click();
      is("the page it stayed on", await inPage(main, "/unsaved", "t.value"), "words");
      await go(home);
      await box.getByRole("button", { name: "Leave" }).click();
      await tab("Home", true).waitFor();
      await go("http://127.0.0.1:9/");
      await box.getByText("This page did not open").waitFor();
      is("a failed page", (await state(":9"))?.failed, true);
      await page.screenshot({ path: join(target, "failed.png") });
      await go(home);
      await tab("Home", true).waitFor();
      await box.waitFor({ state: "detached" });
      says("a page's questions, its sign-in, unsaved words and a page that does not open show over it");

      is("find", await call("browser_find", { id: (await state(home)).id, text: "kite", back: false }), { at: 1, of: 3 });
      is("the next", await call("browser_find", { id: (await state(home)).id, text: "kite", back: false }), { at: 2, of: 3 });
      is("the one before", await call("browser_find", { id: (await state(home)).id, text: "kite", back: true }), { at: 1, of: 3 });
      is("what is not there", await call("browser_find", { id: (await state(home)).id, text: "zebra", back: false }), { at: 0, of: 0 });
      await key(main, home, "=", ["control"]);
      await when("the larger page", async () => (await state(home)).zoom === 1.1);
      await when("the zoom on the disk", async () => JSON.parse(readFileSync(join(app.layout.dataDir, "browser", "zoom.json")))["127.0.0.1"] === 1.1);
      await key(main, home, "0", ["control"]);
      await when("100 %", async () => (await state(home)).zoom === 1);
      await key(main, home, "F12");
      await key(main, home, "l", ["control"]);
      await when("Feresa's keys", () => page.evaluate(() => window.keys.join() === "F12,KeyL"));
      await page.keyboard.press("Escape");
      const top = Array.from({ length: 24 }, (_, i) => [(i + 0.5) * 60, 14]);
      if (!(await hits(top)).includes(2)) fail("nothing at the top moves the window, so this proves nothing");
      await press(main, home, "#full");
      await when("full screen", async () => (await state(home)).full_screen);
      await when("the page over all of the window", async () => ((area) => area.y === 0 && area.x === 0)(await page.locator(".web-page.is-front").boundingBox()));
      is("the top of a page in full screen", (await hits(top)).filter((one) => one === 2), []);
      is("the window's size", await main((electron) => electron.BrowserWindow.getAllWindows()[0].isFullScreen()), false);
      await key(main, home, "Escape");
      await when("the end of full screen", async () => !(await state(home)).full_screen);
      const front = async () => (await page.locator(".web-page.is-front").boundingBox()).y;
      const leave = async () => {
        await page.mouse.move(400, 400);
        for (const comesBack of [true, false]) {
          await when("the way out to go", async () => (await exit.boundingBox()).y < -20);
          await page.mouse.move(await page.evaluate(() => innerWidth / 2), 1);
          await when("the way out at the top edge", async () => (await exit.boundingBox()).y === 12);
          if (comesBack) await page.mouse.move(400, 400);
        }
        await exit.click();
      };
      await key(main, home, "F11");
      await when("a page over all of the window by F11", async () => (await front()) === 0);
      is("a site's own full screen", (await state(home)).full_screen, false);
      is("a maximised window", await main((electron) => electron.BrowserWindow.getAllWindows()[0].isMaximized()), false);
      const strip = (await page.locator(".page-full").boundingBox()).height;
      const felt = (await hits(Array.from({ length: strip }, (_, y) => [720, y]))).filter((one) => one === 1).length;
      if (felt === strip) fail("Windows keeps nothing of the top edge, so this proves nothing");
      if (felt < 8) fail(`only ${felt} of the ${strip} pixels that bring back the way out feel the pointer`);
      await leave();
      await when("the page back in its tab", async () => (await front()) > 0);
      await page.getByRole("button", { name: "Full screen", exact: true }).click();
      await when("a page over all of the window by the button", async () => (await front()) === 0);
      await key(main, home, "F11");
      await when("the page back in its tab by F11", async () => (await front()) > 0);
      await press(main, home, "#name", { button: "right" });
      await when("the field's menu", () => main(() => seen.menus.length === 1));
      await sleep(300);
      await press(main, home, "#link", { button: "right" });
      const menus = await when("two menus", () => main(() => seen.menus.length === 2 && seen.menus));
      if (!menus[0].includes("Paste") || !menus[1].includes("Open link in new tab") || !menus[1].includes("Save link")) fail(`the menus have ${JSON.stringify(menus)}`);
      says("find counts, zoom is kept for the site, Feresa's keys and full screen work, and a right click has a menu");

      await page.getByRole("combobox", { name: "Address" }).focus();
      await call("browser_open", { id: (await state(home)).id, address: `${web.address}/grabs` });
      await when("the page that wants the keyboard", async () => (await state("/grabs"))?.title === "Grabs");
      await sleep(500);
      is("who has the keyboard", await page.evaluate(() => document.activeElement.getAttribute("aria-label")), "Address");
      await call("browser_open", { id: (await state("/grabs")).id, address: home, scroll: 900 });
      await when("where it was", () => inPage(main, home, "scrollY === 900"));
      await when("its place", async () => Object.values((await call("browser_settle", { tabs: [] })).scroll).includes(900));
      await main((electron, home) => pageAt(home).forcefullyCrashRenderer(), home);
      await when("the word that it stopped", async () => (await state(home)).gone);
      await call("browser_act", { id: (await state(home)).id, action: "reload" });
      await when("the page again, where it was", async () => !(await state(home)).gone && (await inPage(main, home, "scrollY").catch(() => 0)) === 900);
      says("a page does not take the keyboard, and comes back where it was, also after it crashed");

      const side = (button) =>
        main(
          async (electron, home, button) => {
            const page = electron.webContents.getAllWebContents().find((one) => one.getURL() === home || one.getURL().endsWith("/grabs"));
            for (const type of ["mousePressed", "mouseReleased"]) await page.debugger.sendCommand("Input.dispatchMouseEvent", { type, button, x: 300, y: 200, clickCount: 1 });
          },
          home,
          button,
        );
      const leadsTo = async (button, name, part) => {
        await side(button);
        await tab(name, true)
          .waitFor()
          .catch(async (error) => {
            const at = await main(
              (electron, home) =>
                electron.webContents
                  .getAllWebContents()
                  .filter((one) => one.getURL().startsWith(home))
                  .map((one) => ({ url: one.getURL(), index: one.navigationHistory.getActiveIndex(), of: one.navigationHistory.length(), loading: one.isLoading() })),
              home,
            );
            fail(`the mouse's ${button} button did not lead to ${name}; the pages are ${JSON.stringify(at)}: ${error.message}`);
          });
        await painted(part);
      };
      await leadsTo("back", "Grabs", "/grabs");
      await leadsTo("forward", "Home", home);
      const before = await tab("Linked").count();
      await inPage(main, home, "scrollTo(0, 0)");
      await press(main, home, "#link", { button: "middle" });
      await when("the tab of a middle click", async () => (await tab("Linked").count()) === before + 1);
      await tab("Home", true).waitFor();
      says("the mouse's back and forward go through the page's history, and its middle button opens a tab behind");

      const hostile = `${web.address.replace("127.0.0.1", "localhost")}/hostile`;
      await go(`${web.address}/cookies`);
      await loaded("/cookies");
      await painted("/cookies");
      const opens = async (part, selector, modifiers) => {
        web.told.length = 0;
        await press(main, part, selector, { modifiers });
        const until = Date.now() + patient(4_000);
        while (web.told.length === 0 && Date.now() < until) await sleep(100);
        // A second one would be as wrong.
        await sleep(700);
        return web.told.join();
      };
      is("a link of the site itself", await opens("/cookies", "#own"), "GET lax strict");
      await page.getByRole("tab", { name: "Cookies" }).click();
      await go(hostile);
      await loaded("/hostile");
      await painted("/hostile");
      for (const [selector, modifiers, wanted] of [["#a", [], "GET lax"], ["#a", ["control"], "GET lax"], ["#w", [], "GET lax"], ["#p", [], "POST"], ["#p", ["control"], "POST"], ["#p", ["shift"], "POST"]]) {
        is(`what goes along from another site with ${selector} ${modifiers}`, await opens("/hostile", selector, modifiers), wanted);
        await tab("Hostile").click();
      }
      says("a tab that another site opens takes only the cookies that site may use along");

      const sister = web.address.replace("127.0.0.1", "a.site.localhost");
      await go(`${sister.replace("//a.", "//b.")}/cookies`);
      await loaded("b.site.localhost");
      await go(`${sister}/sister`);
      await loaded("/sister");
      is("a new tab at another name of the site", await opens("/sister", "#tab"), "GET lax strict");
      await page.getByRole("tab", { name: "Sister" }).click();
      is("the same without a new tab, as Chromium decides it", await opens("/sister", "#here"), "GET lax strict");
      says("a site's other names are the same site");
      await go(`${web.address}/asks`);
      await loaded("/asks");
      const name = box.getByRole("textbox", { name: "Name?" });
      for (const [how, wanted] of [
        [() => name.press("Enter"), "kite"],
        [() => name.fill("米 é").then(() => name.press("Enter")), "米 é"],
        [() => name.fill("").then(() => box.getByRole("button", { name: "OK" }).click()), ""],
        [() => name.press("Escape"), null],
        [() => box.getByRole("button", { name: "Cancel" }).click(), null],
      ]) {
        await inPage(main, "/asks", "said = 0");
        await press(main, "/asks", "#ask");
        await name.waitFor();
        is("the field at first", await name.evaluate((field) => [field.value, field === document.activeElement]), ["kite", true]);
        if (wanted === null) await page.screenshot({ path: join(target, "prompt.png") });
        await how();
        is("what the page is told", await when("the answer", async () => ((said) => said !== 0 && [said])(await inPage(main, "/asks", "said"))), [wanted]);
      }
      const inner = async (frame, host) => {
        await inPage(main, "/asks", `heard = []; frames[${frame}].postMessage(0, '*'); 0`);
        if (host !== undefined) {
          await box.getByText(`${host}:${new URL(web.address).port} says`).waitFor();
          await box.getByRole("textbox", { name: "Inner?" }).fill("in it");
          await box.getByRole("button", { name: "OK" }).click();
        }
        return when(`frame ${frame}`, async () => ((heard) => heard.length > 0 && heard)(await inPage(main, "/asks", "heard")));
      };
      is("a frame of the page", await inner(0, "127.0.0.1"), ["in it"]);
      is("one that may open no boxes", await inner(1), [null]);
      is("one of another site, under its own name", await inner(2, "localhost"), ["in it"]);
      says("a page asks for a line of text and gets it, also under a strict policy and in its frames; Cancel and Esc give nothing");
      await go(`${web.address}/prints`);
      await loaded("/prints");
      await main(() => {
        pageAt("/prints").print = () => seen.printed++;
      });
      await key(main, "/prints", "p", ["control"]);
      await when("the print step", () => main(() => seen.printed === 1));
      // It fires the same events and stands as still as with the dialog, which would come up on the screen.
      await main(() => void pageAt("/prints").printToPDF({}));
      await sleep(500);
      await main(() => {
        for (const type of ["mouseDown", "mouseUp"]) pageAt("/prints").sendInputEvent({ type, x: 20, y: 20, button: "left", clickCount: 1 });
      });
      await sleep(16_500);
      is("a page that prints for longer", [(await state("/prints")).gone, await main(() => Promise.race([pageAt("/prints").executeJavaScript("1"), new Promise((done) => setTimeout(done, 300, "stands still"))]))], [false, "stands still"]);
      await when("its answer after that", () => inPage(main, "/prints", "true"));
      says("Ctrl+P prints, and a page that stands still while it prints is not taken for one that hangs");

      await go(`${web.address}/icons`);
      await loaded("/icons");
      await sleep(2_500);
      if (web.icon.asked === 0 || web.icon.open > 1 || web.icon.sent / web.icon.asked > 5_000_000) fail(`icons without an end: ${JSON.stringify(web.icon)}`);
      says("an icon without an end is given up, and one is fetched at a time");
      await go(home);
      await loaded(home);

      const folder = join(app.root, "site");
      mkdirSync(folder);
      const secret = pathToFileURL(join(app.root, "secret.txt")).href;
      writeFileSync(join(app.root, "secret.txt"), "SECRET");
      writeFileSync(join(folder, "style.css"), "body{color:rgb(1,2,3)}");
      const local = (color) => `<!doctype html><title>${color}</title><link rel=stylesheet href=style.css><iframe id=f src="${secret}"></iframe><img id=i src="file://server/share/a.png">
        <script>got=''; fetch(${JSON.stringify(secret)}).then(r=>r.text()).then(t=>got=t,()=>got='no'); onload=()=>inner = String(f.contentDocument)</script>`;
      writeFileSync(join(folder, "index.html"), local("Red"));
      await tab("Home").click();
      await go(join(folder, "index.html"));
      await tab("Red", true).waitFor();
      await when("what the local page read", () => inPage(main, "/site/index.html", "got !== '' && typeof inner === 'string'"));
      is("another file", await inPage(main, "/site/index.html", "[got, inner, getComputedStyle(document.body).color, i.naturalWidth]"), ["no", "null", "rgb(1, 2, 3)", 0]);
      writeFileSync(join(folder, "index.html"), local("Blue"));
      await tab("Blue", true).waitFor();
      await call("browser_open", { id: (await state("/site/")).id, address: "file://server/share/a.html" });
      await page.getByText("This page is on the server server.").first().waitFor();
      const refused = await page.evaluate(() => window.feresaShell.invoke("browser_open", { id: "x", address: "javascript:alert(1)" }).catch((error) => String(error)));
      if (!refused.includes("not the address of a page")) fail(`a script's address: ${refused}`);
      says("a local page has its own files, reloads when they change, and reads no other file and no server's");

      const STORE = `<!doctype html><title>Store</title><iframe id=f src="inner.html"></iframe><iframe id=s sandbox="allow-scripts allow-modals" src="inner.html?boxed"></iframe>
        <script>said = []; onmessage = ({ data }) => said.push(data)</script>`;
      writeFileSync(join(folder, "store.html"), STORE);
      writeFileSync(
        join(folder, "inner.html"),
        `<!doctype html><script>let is; try { is = localStorage.a ?? "nothing" } catch (error) { is = error.name } parent.postMessage(is, "*");
        const store = (detail) => dispatchEvent(new CustomEvent("feresa-store", { detail }));
        if (location.search) store(JSON.stringify({ which: "localStorage", key: "boxed", value: "got out", from: "" })); else for (const wrong of ["{", "null", '{"which":"localStorage","key":1}']) store(wrong);
        onstorage = ({ key, oldValue, newValue }) => parent.postMessage([key, oldValue, newValue, localStorage.getItem(key)].join(), "*")</script>`,
      );
      await go(join(folder, "store.html"));
      await tab("Store", true).waitFor();
      const inStore = (work) => inPage(main, "/site/store.html", work);
      await when("the frames' words", async () => (await inStore("said.length")) === 2);
      is("a frame of its own, and a sandboxed one", (await inStore("said")).sort(), ["SecurityError", "nothing"]);
      is(
        "what a local page keeps",
        await inStore(`(() => {
          localStorage.setItem("a", 1); localStorage.b = "two"; localStorage.gone = "x"; delete localStorage.gone; sessionStorage.setItem("s", "tab");
          return [localStorage.getItem("a"), localStorage.b, localStorage.gone, localStorage.getItem("gone"), "b" in localStorage, "c" in localStorage, localStorage.length, localStorage.key(1),
            Object.keys(localStorage), JSON.stringify(localStorage), localStorage instanceof Storage, sessionStorage.length] })()`),
        ["1", "two", null, null, true, false, 2, "b", ["a", "b"], '{"a":"1","b":"two"}', true, 1],
      );
      await when("the word of it in its frame", async () => (await inStore("said")).includes("a,,1,1"));
      is("more than fits", await inStore("(() => { try { localStorage.setItem('big', 'x'.repeat(5_000_001)) } catch (error) { return [error.name, localStorage.length] } })()"), ["QuotaExceededError", 2]);
      await inStore("localStorage.setItem('big', 'é'.repeat(2_000_000)); isOld = true; onbeforeunload = () => void localStorage.setItem('before', 'words'); 0");
      await call("browser_act", { id: (await state("/site/store.html")).id, action: "reload" });
      await when("the page again", () => inStore("typeof isOld === 'undefined' && said.length === 2").catch(() => false));
      is("after a reload", await inStore("[localStorage.a, localStorage.big.length, localStorage.before, sessionStorage.s, said.includes('1')]"), ["1", 2_000_000, "words", "tab", true]);
      const onDisk = join(app.root, "data", "browser", "local-storage.json");
      await when("the big one on the disk", () => readFileSync(onDisk, "utf8").includes("é"));
      const reads = openSync(onDisk);
      await inStore("localStorage.removeItem('big')");
      await sleep(1_500);
      closeSync(reads);
      const kept = JSON.stringify([["a", "1"], ["b", "two"], ["before", "words"]]);
      // Reading it all the time would hold back the very save: Windows replaces no file that is being read.
      await when("all of it on the disk", () => statSync(onDisk).size === kept.length && readFileSync(onDisk, "utf8") === kept);
      writeFileSync(join(folder, "other.html"), "<!doctype html><title>Other</title><script>heard = []; onstorage = ({ key, newValue }) => heard.push([key, newValue].join()); localStorage.early = 'yes'</script>");
      const goInNewTab = async (address) => {
        await app.newTab("Browser");
        const typed = page.getByRole("combobox", { name: "Address" }).last();
        await typed.fill(address);
        await typed.press("Enter");
      };
      await goInNewTab(join(folder, "other.html"));
      const inOther = (work) => inPage(main, "/site/other.html", work);
      await when("the word of another tab", () => inStore("localStorage.early === 'yes'"));
      await inStore("localStorage.b = 'three'");
      await when("the word in another tab", () => inOther("heard.includes('b,three') && localStorage.b === 'three'"));
      await main((_, parts) => Promise.all(parts.map((part, at) => pageAt(part).executeJavaScript(`localStorage.both = '${at}'; 0`))), ["/site/store.html", "/site/other.html"]);
      await sleep(500);
      is("two tabs that write the same at once", await inStore("localStorage.both"), await inOther("localStorage.both"));
      await call("browser_act", { id: (await state("/site/other.html")).id, action: "close" }).catch(() => {});
      // Whether its storage is there before its first script is a race, so one tab alone would not show it.
      for (let at = 1; at <= 6; at++) {
        const file = `first${at}.html`;
        writeFileSync(join(folder, file), `<!doctype html><title>First ${at}</title><script>try { localStorage.first = ${at}; said = localStorage.first } catch (error) { said = String(error) }</script>`);
        await goInNewTab(join(folder, file));
        const said = await when("the first page of a new tab", () => inPage(main, `/site/${file}`, "globalThis.said").catch(() => undefined));
        is("what the first page of a new tab stores", said, String(at));
        await page.getByRole("button", { name: `Close First ${at}`, exact: true }).click();
      }
      await tab("Store").last().click();
      await tab("Store", true).waitFor();
      await go(home);
      await when("the site's page", () => inPage(main, home, "document.readyState === 'complete'").catch(() => false));
      const asked = "(() => { let got = 'none'; addEventListener('feresa-loaded', ({ detail }) => got = detail); dispatchEvent(new CustomEvent('feresa-load', { detail: 'localStorage' })); return [got, typeof feresaStores, localStorage.length] })()";
      is("a site that asks for what local pages keep", await inPage(main, home, asked), ["none", "undefined", 0]);
      says("a local page keeps what it stores, through a reload too, and no site gets at it");

      await go(`${web.address}/unsaved`);
      await when("the page that will hang", async () => (await inPage(main, "/unsaved", "document.readyState").catch(() => "")) === "complete");
      await main((electron, part) => void pageAt(part).executeJavaScript("setTimeout(() => { for (;;); }, 100)"), "/unsaved");
      await sleep(500);
      await key(main, "/unsaved", "a");
      await until("the word that it hangs", 60_000, async () => (await state("/unsaved")).gone);
      await call("browser_act", { id: (await state("/unsaved")).id, action: "reload" });
      await when("the page that answers again", async () => !(await state("/unsaved")).gone && (await inPage(main, "/unsaved", "1 + 1").catch(() => 0)) === 2);
      await inPage(main, "/unsaved", "onbeforeunload = null; document.body.style.height = '9000px'; scrollTo(0, 2000); 0");
      await sleep(4_000);
      await main((electron, part) => void pageAt(part).executeJavaScript("setTimeout(() => { for (;;); }, 100)"), "/unsaved");
      await sleep(500);
      await key(main, "/unsaved", "a");
      await until("the word that it hangs again", 60_000, async () => (await state("/unsaved")).gone);
      writeFileSync(join(folder, "tall.html"), "<!doctype html><title>Tall</title><body style='height: 9000px'>");
      await go(join(folder, "tall.html"));
      await when("the page after it", () => inPage(main, "/site/tall.html", "document.readyState === 'complete'").catch(() => false));
      await sleep(1_000);
      is("how far down the next page is", await inPage(main, "/site/tall.html", "scrollY"), 0);
      says("a page that hangs says so, reloads, and gives way to another");

      await go(home);
      await tab("Home", true).waitFor();
      await when("the page with the clock's link", () => inPage(main, home, "document.readyState === 'complete'").catch(() => false));
      await press(main, home, "#clock");
      await tab("Clock", true).waitFor();
      const { id: clock } = await when("the clock page", () => state("/clock"));
      await page.getByRole("tab", { name: "Home", selected: false }).last().click();
      // Chromium takes every page Playwright holds for one in view, and lets none of those sleep.
      await app.browser.close();
      const ticksIn = async (ms) => {
        const from = web.ticks();
        await sleep(ms);
        return web.ticks() - from;
      };
      await sleep(5_000);
      if ((await ticksIn(3_000)) === 0) fail("a page just out of view sleeps already");
      await main(() => {
        const now = Date.now;
        Date.now = () => now() + 11 * 60_000;
      });
      await sleep(5_000);
      is("the ticks of a sleeping page", await ticksIn(3_000), 0);
      await main((electron, id) => {
        const face = electron.BrowserWindow.getAllWindows()[0].webContents;
        return face.executeJavaScript(`void window.feresaShell.invoke("browser_place", { id: ${JSON.stringify(id)} })`);
      }, clock);
      await when("the page awake", async () => (await ticksIn(500)) > 0);
      says("a page nobody saw for ten minutes sleeps, and wakes when it is in front");

      const asks = (name, args) =>
        main(
          (electron, name, args) => {
            const face = electron.BrowserWindow.getAllWindows()[0].webContents;
            return face.executeJavaScript(`window.feresaShell.invoke(${JSON.stringify(name)}, ${JSON.stringify(args)})`);
          },
          name,
          args,
        );
      await asks("browser_place", { id: null });
      await main(() => {
        const now = Date.now;
        Date.now = () => now() + 11 * 60_000;
      });
      await sleep(5_000);
      is("the ticks of the page asleep again", await ticksIn(3_000), 0);
      const { text: slept } = await asks("browser_use", { id: clock, task: { tool: "open", url: "" } });
      await asks("browser_use", { id: clock, task: { tool: "act", action: "click", at: /\[(e\d+) button "Tap"/.exec(slept)?.[1] ?? fail(`no button in ${slept}`) } });
      await when("Claude's click in it", () => main(() => pageAt("/clock").getTitle() === "Tapped"));
      says("Claude wakes a page that sleeps");
    });
    await withApp(async (app) => {
      const main = await reachMain(app);
      app.isMute = false;
      await app.start();
      await main((electron) => {
        const mute = (one) => one.setAudioMuted(true);
        electron.webContents.getAllWebContents().forEach(mute);
        electron.app.on("web-contents-created", (_event, one) => mute(one));
      });
      await app.addProject();
      await app.newSession();
      await app.say("hello");
      await app.page.locator(".chat-row").getByText("ok", { exact: true }).waitFor();
      await app.page.evaluate(() => window.feresaShell.listen("feresa://browser/state", (one) => (window.told = one)));
      await app.visit(`${web.address}/sounds`, "Sounds");
      await until("the page with sounds", 8_000, () => inPage(main, "/sounds", "document.readyState === 'complete'").catch(() => false), 60);
      if (!(await main(() => pageAt("/sounds").isAudioMuted()))) fail("the page is not muted");
      const holds = (wanted) => until(`the hold ${wanted}`, 12_000, async () => ((await app.page.evaluate(() => window.told.holds)) ?? "none") === wanted, 60);
      await holds("none");
      for (const one of ["sound", "v"]) {
        await inPage(main, "/sounds", `${one}.play().then(() => 0)`, true);
        await holds("playing");
        await inPage(main, "/sounds", `${one}.pause()`);
        await holds("none");
      }
      says("a page that plays sound or a video holds an update back until it is paused");
    });
  } finally {
    web.close();
  }
}
