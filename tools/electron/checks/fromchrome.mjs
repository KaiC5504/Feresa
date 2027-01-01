// The cookies of a real Chrome, with a profile of its own and no window, through Feresa's extension into the pages. It
// names cookies and shows only values it made up.

import { spawn, spawnSync } from "node:child_process";
import { copyFileSync, cpSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { CORE, DESKTOP, freePort, HELPER, patient, sleep, until } from "../../e2e-lib.mjs";
import { fail, launcher, packed, target, withApp } from "../app.mjs";

const SITE = "www.feresa-test.localhost";
const EXTENSION = "chrome-extension://bagpilkcmeoacejghlknphbfdmbmcjke/";
const KEY = "HKCU\\Software\\Google\\Chrome\\NativeMessagingHosts\\dev.feresa.cookies";
const CHROME = [process.env.ProgramFiles, process.env["ProgramFiles(x86)"], process.env.LOCALAPPDATA]
  .map((folder) => join(folder ?? "", "Google", "Chrome", "Application", "chrome.exe"))
  .find(existsSync);

/** Makes the cookies of whoever asks for `/sign-in?<value>` and keeps what each address was sent. */
async function serveSignIns() {
  const sent = {};
  const server = createServer((request, response) => {
    const host = request.headers.host.split(":")[0];
    const { pathname, search } = new URL(request.url, "http://localhost");
    const value = search.slice(1);
    sent[`${host}${pathname}`] = (request.headers.cookie ?? "").split("; ").filter(Boolean).sort().join(" ");
    const made = {
      "/sign-in": [
        `a-deep=${value}; Path=/deep; HttpOnly`,
        `b-dated=${value}; Max-Age=86400; Domain=feresa-test.localhost`,
        `c-lax=${value}; Domain=feresa-test.localhost; SameSite=Lax`,
        `d-strict=${value}; Secure; SameSite=Strict`,
        `e-none=${value}; Secure; SameSite=None`,
        `__Host-f=${value}; Secure; Path=/; HttpOnly`,
        `g-plain=${value}`,
      ],
      "/framed": value ? [`p-framed=${value}; Secure; SameSite=None; Partitioned`] : [],
    }[pathname];
    response.writeHead(200, { "content-type": "text/html", ...(made ? { "set-cookie": made } : {}) });
    const frame = pathname === "/sign-in" || pathname === "/deep" ? `<iframe src="http://localhost:${port}/framed${search}"></iframe>` : "";
    response.end(`<!doctype html><title>${host}${pathname}</title>${frame}`);
  });
  const port = await freePort();
  await new Promise((done) => server.listen(port, "127.0.0.1", done));
  return { sent, at: (host, path) => `http://${host}:${port}${path}`, close: () => server.close() };
}

/** Only through its pipe does Chrome load an extension for a program. */
function startChrome(profile, env) {
  const flags = ["--headless=new", "--remote-debugging-pipe", "--enable-unsafe-extension-debugging", "--no-first-run", "--mute-audio", `--user-data-dir=${profile}`];
  const chrome = spawn(CHROME, flags, { env: { ...process.env, ...env }, stdio: ["ignore", "ignore", "ignore", "pipe", "pipe"] });
  const waiting = new Map();
  let last = 0;
  let left = "";
  chrome.stdio[4].setEncoding("utf8").on("data", (data) => {
    const all = (left + data).split("\0");
    left = all.pop();
    for (const told of all.map((one) => JSON.parse(one))) {
      const { done, failed } = waiting.get(told.id) ?? {};
      waiting.delete(told.id);
      if (told.error) failed?.(new Error(told.error.message));
      else done?.(told.result);
    }
  });
  const send = (method, params = {}, sessionId = undefined) =>
    new Promise((done, failed) => {
      waiting.set(++last, { done, failed });
      chrome.stdio[3].write(`${JSON.stringify({ id: last, method, params, sessionId })}\0`);
    });
  return {
    send,
    async open(url) {
      return this.at((await send("Target.createTarget", { url })).targetId);
    },
    async at(targetId) {
      const { sessionId } = await send("Target.attachToTarget", { targetId, flatten: true });
      return {
        value: async (expression) => (await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true, userGesture: true }, sessionId)).result.value,
        picture: async (path) => {
          writeFileSync(path, Buffer.from((await send("Page.captureScreenshot", {}, sessionId)).data, "base64"));
        },
        close: () => send("Target.closeTarget", { targetId }),
      };
    },
    async close() {
      const ended = new Promise((done) => chrome.once("exit", done));
      await Promise.race([send("Browser.close").catch(() => {}), ended]);
      await Promise.race([ended, sleep(5_000)]);
      if (chrome.exitCode === null) spawnSync("taskkill", ["/PID", String(chrome.pid), "/T", "/F"]);
    },
  };
}

const registered = () => spawnSync("reg", ["query", KEY, "/ve"], { encoding: "utf8" }).stdout.match(/REG_SZ\s+(.+?)\r?\n/)?.[1];

export default async function check(says) {
  if (CHROME === undefined) fail("Chrome is not installed");
  const expect = (what, got, wanted) => {
    if (got !== wanted) fail(`${what}: "${got}", not "${wanted}"`);
  };
  const before = registered();
  const web = await serveSignIns();
  try {
    await withApp(async (app) => {
      let chrome;
      try {
        const install = join(app.root, "install");
        const program = join(install, DESKTOP);
        mkdirSync(install, { recursive: true });
        copyFileSync(launcher("from-chrome"), program);
        for (const name of [CORE, HELPER]) copyFileSync(join(packed, name), join(install, name));
        const start = () => app.start([`--install-dir=${install}`]);
        const { sent } = web;
        const sentTo = async (host, path) => {
          delete sent[`${host}${path}`];
          await app.visit(web.at(host, path), `${host}${path}`);
          return sent[`${host}${path}`];
        };

        await start();
        await app.addProject();
        await app.newSession();
        await app.say("hello");
        await app.page.locator(".chat-row").getByText("ok", { exact: true }).first().waitFor();
        await app.visit(web.at(SITE, "/sign-in?feresa"), `${SITE}/sign-in`);
        await app.page.getByRole("button", { name: "Browser menu" }).click();
        await app.page.getByRole("menuitem", { name: "Cookies from Chrome" }).click();
        const steps = app.page.getByRole("dialog", { name: "Cookies from Chrome" });
        const folder = await steps.locator("code").nth(1).textContent();
        await app.page.screenshot({ path: join(target, "from-chrome-steps.png") });
        await steps.getByRole("button", { name: "Done" }).click();
        // Loaded again after the restart, it would set Feresa's own cookies over Chrome's.
        await app.page.getByRole("button", { name: /^Close .*sign-in/ }).evaluate((one) => one.click());
        await app.page.getByRole("tab", { name: /sign-in/ }).waitFor({ state: "detached" });
        says("the menu shows the steps, and the folder to load is there");

        chrome = startChrome(join(app.root, "chrome"), { FERESA_DATA_DIR: app.layout.dataDir });
        const { id } = await chrome.send("Extensions.loadUnpacked", { path: folder });
        expect("the extension's id", `chrome-extension://${id}/`, EXTENSION);
        const visited = async (host, path) => {
          const page = await chrome.open(web.at(host, path));
          await until(`${host}${path} in Chrome`, 10_000, () => page.value(`document.readyState === "complete" && location.pathname !== "blank"`), 50);
          await page.close();
        };
        await visited(SITE, "/sign-in?chrome");
        const there = (await chrome.send("Storage.getCookies")).cookies.map(({ name }) => name).sort().join(" ");
        expect("Chrome itself has", there, "__Host-f a-deep b-dated c-lax d-strict e-none g-plain p-framed");

        /** What the button's window says in the end, opened from a tab that must copy nothing by itself. */
        const press = async (extension = EXTENSION, picture = undefined) => {
          const answer = (page) => until("an answer in Chrome", 30_000, () => page.value(`document.getElementById("track")?.hidden && document.getElementById("says").textContent`), 50);
          const windows = async () => (await chrome.send("Target.getTargets")).targetInfos.filter(({ url }) => url === `${extension}popup.html`).map(({ targetId }) => targetId);
          const tab = await chrome.open(`${extension}popup.html`);
          expect("in a tab the extension says", await answer(tab), "Press Feresa's logo in Chrome's toolbar to copy your cookies.");
          const before = await windows();
          await tab.value("chrome.action.openPopup()");
          const [id] = await until("the button's window", 10_000, async () => {
            const opened = (await windows()).filter((id) => !before.includes(id));
            return opened.length > 0 && opened;
          }, 50);
          const popup = await chrome.at(id);
          const said = await answer(popup);
          if (picture) await popup.picture(join(target, picture));
          await popup.close();
          await tab.close();
          return said;
        };

        const other = join(app.root, "another-extension");
        cpSync(folder, other, { recursive: true });
        const { key: _, ...manifest } = JSON.parse(readFileSync(join(folder, "manifest.json"), "utf8"));
        writeFileSync(join(other, "manifest.json"), JSON.stringify(manifest));
        const another = await chrome.send("Extensions.loadUnpacked", { path: other });
        const kept = "b-dated=feresa c-lax=feresa d-strict=feresa e-none=feresa";
        const refused = await press(`chrome-extension://${another.id}/`);
        if (!refused.startsWith("Chrome could not reach Feresa.")) fail(`another extension is told "${refused}"`);
        const message = Buffer.from(JSON.stringify({ cookies: [] }));
        const length = Buffer.alloc(4);
        length.writeUInt32LE(message.length);
        const byHand = spawnSync(program, [EXTENSION], { input: Buffer.concat([length, message]), env: { ...process.env, FERESA_DATA_DIR: app.layout.dataDir }, encoding: "utf8" });
        expect("started by another program it says", `${byHand.status} ${byHand.stdout}${byHand.stderr.trim()}`, "1 Only Chrome can start this.");
        if (!(await sentTo(SITE, "/untouched")).includes(kept)) fail(`a refused copy changed something: ${sent[`${SITE}/untouched`]}`);
        const tab = await chrome.open(`${EXTENSION}popup.html`);
        await until("the page in a tab", 10_000, () => tab.value(`document.getElementById("track")?.hidden`), 50);
        await tab.close();
        if (!(await sentTo(SITE, "/untouched")).includes(kept)) fail(`the page in a tab changed something: ${sent[`${SITE}/untouched`]}`);
        says("another extension, another program and the page in a tab are turned away, and nothing changes");

        // No site can give Chrome a cookie that Feresa's browser refuses, so the extension adds one.
        const popup = join(folder, "popup.js");
        const own = readFileSync(popup, "utf8");
        const refusable = { name: "__Host-bad", value: "x", domain: SITE, hostOnly: true, path: "/", secure: false, httpOnly: false, sameSite: "lax", session: true };
        writeFileSync(popup, own.replace("{ cookies }", `{ cookies: [${JSON.stringify(refusable)}, ...cookies] }`));
        const began = Date.now();
        expect("the extension says", await press(EXTENSION, "from-chrome-popup.png"), "8cookies are in Feresa now. 1 did not come over.");
        writeFileSync(popup, own);
        const card = app.page.locator(".page-note").filter({ hasText: "came from Chrome" });
        await card.waitFor({ timeout: patient(5_000) });
        expect("Feresa says", await card.innerText(), "8 cookies came from Chrome\n1 did not. Reload a page to be signed in there.");
        await app.page.screenshot({ path: join(target, "from-chrome-card.png") });
        says(`both say 8 came and 1 did not, ${Date.now() - began} ms after the press`);

        const all = "__Host-f=chrome a-deep=chrome b-dated=chrome c-lax=chrome d-strict=chrome e-none=chrome g-plain=chrome";
        delete sent["localhost/framed"];
        expect("the site is sent", await sentTo(SITE, "/deep"), all);
        await until("the page inside", 5_000, async () => sent["localhost/framed"] !== undefined, 50);
        expect("the site inside it", sent["localhost/framed"], "p-framed=chrome");
        expect("that site by itself", await sentTo("localhost", "/alone"), "");
        expect("the parent's own page", await sentTo("feresa-test.localhost", "/parent"), "b-dated=chrome c-lax=chrome");
        says("every kind is sent as Chrome would, over what Feresa had, and the one it refused stopped no other");

        await app.closeWindow();
        expect("with Feresa closed the extension says", await press(), "Open Feresa, then press again.");
        await start();
        const after = await sentTo(SITE, "/deep");
        for (const one of ["a-deep=chrome", "g-plain=chrome", "__Host-f=chrome"]) if (!after.includes(one)) fail(`after a restart ${one} is gone: "${after}"`);
        says("a closed Feresa is told, and what came lasts through a restart");
      } finally {
        // Its profile is in the app's folder, which goes next.
        await chrome?.close();
      }
    });
  } finally {
    web.close();
    if (before === undefined) spawnSync("reg", ["delete", KEY, "/f"]);
    else spawnSync("reg", ["add", KEY, "/ve", "/d", before, "/f"]);
  }
}
