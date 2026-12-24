// An update that changes only the interface goes into the window that runs, and the web pages in it notice nothing.

import { appendFileSync, copyFileSync, cpSync, mkdirSync, readdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { CORE, coreFile, DESKTOP, freePort, HELPER, ps, running, sleep, stamp, until } from "../../e2e-lib.mjs";
import { fail, packed, release, target, withApp } from "../app.mjs";
import { record, strangers } from "../frames.mjs";
import { inPage, press, reachMain } from "../main-process.mjs";
import { placeWindow } from "../place.mjs";

const HOME = `<!doctype html><title>Home</title><body style="margin:0;background:rgb(10,200,30)"><input id=name><textarea id=words></textarea><video id=v muted></video><canvas id=c></canvas>
<button id=open style="position:fixed;bottom:0;left:0" onclick="popup = window.open('/sign-in','sign','width=400,height=300')">Open</button><div style="height:4000px"></div><script>
born = Math.random(); heard = []; addEventListener("message", (event) => heard.push(event.data));
const paint = c.getContext("2d"); setInterval(() => paint.fillRect(Math.random() * 99, 0, 9, 9), 50); v.srcObject = c.captureStream(); v.play();
</script>`;
const SIGN_IN = `<!doctype html><title>Sign in</title><input id=password type=password><script>born = Math.random()</script>`;
/** Of a frame, more than what a notice that comes or goes moves about, and less than the words of the interface. */
const STRANGE = 0.015;

async function site() {
  const port = await freePort();
  const server = createServer(({ url }, answer) => answer.writeHead(200, { "content-type": "text/html" }).end(url === "/sign-in" ? SIGN_IN : HOME));
  await new Promise((done) => server.listen(port, "127.0.0.1", done));
  return { address: `http://127.0.0.1:${port}/`, close: () => (server.closeAllConnections(), server.close()) };
}

/** The packed window with an interface of its own: `line` runs in it first. With `newStyles` its stylesheet is another file. */
function another(name, line, newStyles = false) {
  const folder = join(target, `interface-${name}`);
  rmSync(folder, { recursive: true, force: true });
  cpSync(packed, folder, { recursive: true });
  const page = join(folder, "resources", "app", "page");
  const [, script] = readFileSync(join(page, "index.html"), "utf8").match(/<script type="module"[^>]* src="\/assets\/([^"]+)"/);
  if (newStyles) {
    const html = readFileSync(join(page, "index.html"), "utf8");
    const [, sheet] = html.match(/<link rel="stylesheet"[^>]* href="\/assets\/([^"]+)"/);
    renameSync(join(page, "assets", sheet), join(page, "assets", `styles-${name}.css`));
    writeFileSync(join(page, "index.html"), html.replaceAll(sheet, `styles-${name}.css`));
  }
  // As in a real build, whatever uses the changed script has a new name too: a module is loaded once for each address.
  const parts = readdirSync(join(page, "assets"));
  const own = new Map(parts.filter((file) => file.endsWith(".js")).map((file) => [file, file.replace(/\.js$/, `-${name}.js`)]));
  for (const file of [join(page, "index.html"), ...[...own.keys()].map((one) => join(page, "assets", one))])
    writeFileSync(file, readFileSync(file, "utf8").replace(/[\w.-]+\.js\b/g, (found) => own.get(found) ?? found));
  for (const [from, to] of own) renameSync(join(page, "assets", from), join(page, "assets", to));
  const main = join(page, "assets", own.get(script));
  writeFileSync(main, `${line}\n${readFileSync(main, "utf8")}`);
  return { name, folder };
}

export default async function check(says) {
  const web = await site();
  try {
    await withApp(async (app) => {
      const { dataDir } = app.layout;
      const [install, updateDir] = [join(app.root, "install"), join(dataDir, "update")];
      mkdirSync(install, { recursive: true });
      for (const name of [CORE, HELPER]) copyFileSync(join(release, name), join(install, name));
      writeFileSync(join(install, DESKTOP), "before");
      app.folder = placeWindow(packed, "before", dataDir);
      app.flags = [`--install-dir=${install}`];
      const [, app_version, protocol, schema, least, most] = ps(`& '${join(release, CORE)}' --version`).match(
        /^feresa-core (\S+) \(protocol (\d+), schema (\d+), helper-protocol (\d+)-(\d+)\)/,
      );
      const stage = ({ name, folder }, newCore = false, brokenCore = false) => {
        placeWindow(folder, name, dataDir);
        mkdirSync(updateDir, { recursive: true });
        writeFileSync(join(updateDir, DESKTOP), name);
        for (const file of [CORE, HELPER]) copyFileSync(join(install, file), join(updateDir, file));
        // It ends at once, as it is given no folder of a helper's.
        if (brokenCore) copyFileSync(join(release, "feresa-fake-claude.exe"), join(updateDir, CORE));
        if (newCore) appendFileSync(join(updateDir, CORE), "another");
        const manifest = {
          app_version,
          protocol_version: Number(protocol),
          schema_version: Number(schema),
          built_ms: Date.now(),
          desktop: stamp(join(updateDir, DESKTOP)),
          core: stamp(join(updateDir, CORE)),
          helper: stamp(join(updateDir, HELPER)),
          helper_protocol: [Number(least), Number(most)],
          window: name,
        };
        writeFileSync(join(updateDir, "manifest.json"), JSON.stringify(manifest));
      };
      const main = await reachMain(app);
      await app.start();
      await app.addProject();
      const { page } = app;
      const pid = app.window.pid;
      await app.newSession();
      await app.say("say hello");
      await page.locator(".chat-row").filter({ hasText: "hello" }).last().waitFor({ timeout: 20_000 });
      await page.getByRole("button", { name: "Stop", exact: true }).waitFor({ state: "hidden" });
      await app.say(`use open_file ${JSON.stringify({ path: "readme.md", line: 1, message: "Look here." })}`);
      const file = page.getByRole("tab", { name: "readme.md" });
      await file.waitFor({ timeout: 30_000 });
      if ((await file.getAttribute("aria-selected")) !== "true") await file.click();
      await page.locator(".cm-content").getByText("Atlas").click();
      await page.keyboard.type("mine");
      const unsaved = page.getByRole("button", { name: "Close readme.md, not saved" });
      await unsaved.waitFor();
      await page.getByRole("button", { name: "Stop", exact: true }).waitFor({ state: "hidden" });
      await app.visit(web.address, "Home");
      await press(main, web.address, "#name");
      await main((electron, at) => globalThis.pageAt(at).insertText("half a name"), web.address);
      await inPage(main, web.address, "scrollTo(0, 700)");
      const own = () => inPage(main, web.address, "({ born, typed: document.querySelector('#name').value, plays: !v.paused, at: v.currentTime, down: scrollY })");
      const before = await until("the video", 10_000, async () => {
        const now = await own();
        return now.at > 0 && now;
      });
      if (before.typed !== "half a name" || !before.plays) fail(`the page did not start as it should: ${JSON.stringify(before)}`);

      // What a tab brings of its own comes when that tab is opened.
      const look = () =>
        page.evaluate(() => {
          const from = [...document.styleSheets].map(({ href }) => href ?? "").filter((href) => /\/(index|styles)-[^/]*$/.test(href));
          return { sheets: from.length, as: getComputedStyle(document.querySelector(".sidebar-top")).display, from: from.join(" ") };
        });
      const looked = await look();
      if (looked.sheets !== 1) fail(`the interface starts with ${looked.sheets} stylesheets of its own`);
      const isSame = async () => {
        const looks = await look();
        if (looks.sheets !== looked.sheets || looks.as !== looked.as) fail(`the interface has other styles: ${JSON.stringify([looked, looks])}`);
        const now = await own();
        for (const what of ["born", "typed", "plays", "down"]) if (now[what] !== before[what]) fail(`the page's ${what} went from ${before[what]} to ${now[what]}`);
        if (now.at <= before.at) fail("the video stood still");
        if (app.window.exitCode !== null || !running(pid)) fail("the window was replaced");
        const front = await main((electron, at) => electron.webContents.getAllWebContents().length + " " + globalThis.pageAt(at).isDestroyed(), web.address);
        const box = await page.locator(".web-page.is-front webview").boundingBox();
        if (box === null || box.width < 300) fail(`the page is not in view any more: ${front} ${JSON.stringify(box)}`);
      };
      const swapsTo = async (name) => {
        await until(`the interface ${name}`, 40_000, () => page.evaluate((name) => globalThis.interfaceIs === name, name), 50);
        await until("the update's end", 20_000, () => page.evaluate(() => globalThis.feresaInterface.swaps === undefined), 50);
      };
      const shows = async (name, work) => {
        const stop = await record(page);
        await work();
        await sleep(1_000);
        const frames = await stop();
        const strange = await strangers(frames);
        const worst = Math.max(...strange);
        if (frames.length < 3) fail(`only ${frames.length} pictures were taken`);
        if (process.env.FERESA_KEEP_FRAMES) frames.forEach(({ src }, i) => writeFileSync(join(target, `frame-${name}-${String(i).padStart(3, "0")}-${strange[i]}.jpg`), Buffer.from(src.split(",")[1], "base64")));
        if (process.env.FERESA_KEEP_FRAMES) console.log(strange.join(' '));
        return { worst, frames: frames.length };
      };

      const first = await shows("swap", async () => {
        stage(another("one", `globalThis.interfaceIs = "one";`));
        await swapsTo("one");
      });
      await isSame();
      if (first.worst > STRANGE) fail(`${first.worst * 100} % of a picture was neither the old interface nor the new one`);
      await page.getByRole("status").getByText("Updated, nothing was stopped", { exact: true }).waitFor({ timeout: 10_000 });
      says(`an interface goes into the window as it is: a page in front keeps its text, video and place, and none of ${first.frames} pictures shows anything else`);
      // The check of pictures is worth something only if it sees an interface that is gone for a moment.
      const gone = await shows("gone", async () => {
        await sleep(300);
        await page.evaluate(() => (document.getElementById("root").style.visibility = "hidden"));
        await sleep(150);
        await page.evaluate(() => (document.getElementById("root").style.visibility = ""));
      });
      if (gone.worst <= STRANGE) fail("the pictures do not show an interface that is gone for a moment");

      await press(main, web.address, "#open");
      await page.getByRole("tab", { name: "Sign in", selected: true }).waitFor();
      await press(main, "/sign-in", "#password");
      await main((electron) => globalThis.pageAt("/sign-in").insertText("secret"));
      const popup = () => inPage(main, "/sign-in", "({ born, typed: password.value })");
      const signing = await popup();
      const core = coreFile(app.layout).pid;
      stage(another("two", `globalThis.interfaceIs = "two";`, true), true);
      await page.getByRole("status").getByRole("button", { name: "Update", exact: true }).waitFor({ timeout: 20_000 });
      await page.getByRole("status").getByRole("button", { name: "Update" }).click();
      await swapsTo("two");
      if (!(await look()).from.endsWith("/styles-two.css")) fail("the new interface has the styles of the one before");
      if (JSON.stringify(await popup()) !== JSON.stringify(signing)) fail("the sign-in window was not left as it was");
      await inPage(main, "/sign-in", "opener.postMessage('signed in', '*')");
      if ((await inPage(main, web.address, "heard.join()")) !== "signed in") fail("the sign-in window lost the page that opened it");
      await until("the new core", 20_000, async () => coreFile(app.layout).pid !== core);
      await page.getByRole("tab", { name: "Sign in", selected: true }).waitFor();
      await page.getByRole("tab", { name: "Home" }).click();
      await isSame();
      await file.click();
      await page.locator(".cm-content").getByText("mine").waitFor();
      await unsaved.waitFor();
      if (!(await page.evaluate(() => [...document.styleSheets].some(({ href }) => href?.includes("/TextEditor-"))))) fail("the file's tab has no styles");
      await page.getByRole("tab", { name: "Home" }).click();
      says("so does one with a new core: a file keeps the text that is not saved, and a sign-in window with a password stays, tied to the page that opened it");

      const broken = {
        three: 'throw new Error("It does not start.");',
        five: 'globalThis.feresaCarried = new Proxy({}, { get: () => { throw new Error("It breaks as it draws."); } });',
      };
      for (const [name, line] of Object.entries(broken)) {
        stage(another(name, line, true));
        await page.getByText("Feresa went back to the version before", { exact: false }).waitFor({ timeout: 40_000 });
        if (!(await page.evaluate(() => globalThis.interfaceIs === "two"))) fail("another interface is there");
        await isSame();
        await page.getByRole("tab", { name: "Home", selected: true }).waitFor();
        if (readFileSync(join(install, DESKTOP), "utf8") !== "two") fail("the program from before is not back in place");
        await page.getByRole("button", { name: "Dismiss" }).first().click();
      }
      says("an interface that does not start gives its place back to the one before, with every page as it is");

      stage(another("four", `globalThis.interfaceIs = "four";`), true, true);
      await page.getByRole("status").getByRole("button", { name: "Update", exact: true }).waitFor({ timeout: 90_000 });
      await page.getByRole("status").getByRole("button", { name: "Update" }).click();
      await page.getByText("Feresa went back to the version before", { exact: false }).waitFor({ timeout: 60_000 });
      await isSame();
      await page.locator(".app-notices .banner").filter({ hasText: "onnect" }).waitFor({ state: "detached", timeout: 30_000 });
      await app.page.getByRole("tab").first().click();
      await app.say("say still here");
      await page.locator(".chat-row").filter({ hasText: "still here" }).last().waitFor({ timeout: 20_000 });
      says("a core that does not start gives its place back too, and the chat goes on");
    });
  } finally {
    web.close();
    for (const name of ["one", "two", "three", "four", "five"]) rmSync(join(target, `interface-${name}`), { recursive: true, force: true });
  }
}
