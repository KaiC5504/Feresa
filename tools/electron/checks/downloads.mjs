// The owner's downloads: named and marked, paused, resumed, stopped, taken over by the faster one, and there after a restart.

import { createServer } from "node:http";
import { existsSync, readFileSync } from "node:fs";
import { randomBytes } from "node:crypto";
import { join } from "node:path";
import { freePort, sleep, until } from "../../e2e-lib.mjs";
import { fail, withApp } from "../app.mjs";
import { inPage, press, reachMain } from "../main-process.mjs";

const SMALL = Buffer.from("a small file");
const BIG = randomBytes(24 * 1024 * 1024);
/** Each connection gets this much a second, as many a server gives. */
const PACE = 2 * 1024 * 1024;

async function site() {
  const asked = [];
  const server = createServer(async (request, response) => {
    const { pathname } = new URL(request.url, "http://x");
    if (pathname === "/")
      return response
        .writeHead(200, { "content-type": "text/html", "set-cookie": "owner=ada" })
        .end("<!doctype html><title>Files</title><a id=small href=/small.txt>s</a><br><a id=slow href=/slow.bin>b</a><br><a id=fast href=/fast.bin>f</a><br><a id=tab target=_blank href=/small.txt>t</a>");
    asked.push({ path: pathname, range: request.headers.range, cookie: request.headers.cookie, agent: request.headers["user-agent"] });
    if (pathname === "/small.txt") return response.writeHead(200, { "content-type": "application/octet-stream", "content-length": SMALL.length }).end(SMALL);
    const parts = pathname === "/fast.bin" ? /^bytes=(\d+)-(\d*)$/.exec(request.headers.range ?? "") : null;
    const from = parts ? Number(parts[1]) : 0;
    const to = parts?.[2] ? Number(parts[2]) : BIG.length - 1;
    const common = { "content-type": "application/octet-stream", etag: '"one"', ...(pathname === "/fast.bin" ? { "accept-ranges": "bytes" } : {}) };
    response.writeHead(parts ? 206 : 200, { ...common, "content-length": to - from + 1, ...(parts ? { "content-range": `bytes ${from}-${to}/${BIG.length}` } : {}) });
    for (let at = from; at <= to && !response.destroyed; at += PACE / 20) {
      response.write(BIG.subarray(at, Math.min(to + 1, at + PACE / 20)));
      await sleep(50);
    }
    response.end();
  });
  const port = await freePort();
  await new Promise((done) => server.listen(port, "127.0.0.1", done));
  return { address: `http://127.0.0.1:${port}`, asked, close: () => (server.closeAllConnections(), server.close()) };
}

export default async function check(says) {
  const web = await site();
  try {
    await withApp("electron", async (app) => {
      const main = await reachMain(app);
      await app.start();
      const { page } = app;
      const home = `${web.address}/`;
      const call = (name, args) => page.evaluate(([name, args]) => window.feresaShell.invoke(name, args), [name, args]);
      const hear = (of) =>
        of.evaluate(() => {
          window.downs = [];
          window.feresaShell.listen("feresa://browser/download", (one) => window.downs.push(one));
        });
      const last = (name) => page.evaluate((name) => window.downs.filter(({ url }) => url.endsWith(name)).at(-1), name);
      const when = (what, test, time = 15_000) => until(what, time, test, 60);
      await hear(page);
      await main((electron) => {
        globalThis.seen = [];
        electron.shell.openPath = async (path) => (seen.push(`open ${path}`), "");
        electron.shell.showItemInFolder = (path) => void seen.push(`show ${path}`);
      });
      await app.addProject();
      await app.newSession();
      await app.say("hello");
      await page.locator(".chat-row").getByText("ok", { exact: true }).waitFor();
      await page.getByRole("button", { name: "Stop", exact: true }).waitFor({ state: "hidden" });
      await sleep(500);
      await app.visit(home, "Files");

      await press(main, home, "#small");
      const small = await when("the small file", async () => ((one) => one?.state === "done" && one)(await last("small.txt")));
      if (!readFileSync(small.path).equals(SMALL)) fail("the small file is not what was sent");
      const mark = readFileSync(`${small.path}:Zone.Identifier`, "utf8");
      if (!/ZoneId=3/.test(mark)) fail(`its mark is ${mark}`);
      await call("browser_download_act", { id: small.id, action: "show" });
      await call("browser_download_act", { id: small.id, action: "open" });
      const seen = await main(() => seen);
      if (seen.join() !== `show ${small.path},open ${small.path}`) fail(`Windows was asked ${seen}`);
      says("a file lands whole under its name with Windows' mark of the web, and opens and shows from the list");

      await press(main, home, "#tab");
      await when("the second small file", async () => (await page.evaluate(() => new Set(window.downs.filter(({ state }) => state === "done").map(({ id }) => id)).size)) === 2);
      const second = await last("small.txt");
      if (second.path === small.path) fail("the second took the first one's name");
      await when("its empty tab to go", async () => (await main((electron) => electron.webContents.getAllWebContents().filter((one) => one.getType() === "webview").length)) === 1);
      says("a second one gets a name of its own, and the empty tab of its link closes");

      await press(main, home, "#slow");
      const slow = await when("the slow file's first bytes", async () => ((one) => one?.received > 0 && one)(await last("slow.bin")));
      await call("browser_download_act", { id: slow.id, action: "pause" });
      await when("the pause", async () => (await last("slow.bin")).state === "paused");
      const held = (await last("slow.bin")).received;
      await sleep(700);
      if ((await last("slow.bin")).received !== held) fail("it went on while paused");
      await call("browser_download_act", { id: slow.id, action: "resume" });
      await when("it going on", async () => ((one) => one.state === "running" && one.received > held)(await last("slow.bin")));
      if (existsSync(slow.path)) fail("an unfinished file has its name already");
      await call("browser_download_act", { id: slow.id, action: "cancel" });
      await when("the end", async () => (await last("slow.bin")).state === "cancelled");
      says("one that only the browser can fetch pauses, goes on and stops");

      await press(main, home, "#fast");
      const fast = await when("the fast file", async () => ((one) => one?.received > 0 && one)(await last("fast.bin")));
      await when("Feresa's own downloader beside it", async () => web.asked.filter(({ path, range }) => path === "/fast.bin" && range).length > 2);
      const ranged = web.asked.find(({ path, range }) => path === "/fast.bin" && range);
      if (ranged.cookie !== "owner=ada" || /electron/i.test(ranged.agent)) fail(`it asked with ${JSON.stringify(ranged)}`);
      await when("it to take over", async () => (await last("fast.bin")).resumes === true);
      await call("browser_download_act", { id: fast.id, action: "pause" });
      const paused = await when("its pause", async () => ((one) => one.state === "paused" && one)(await last("fast.bin")));
      if (paused.received >= BIG.length) fail("it was over before it was paused");
      says("Feresa's faster downloader asks with the page's cookies and takes over");

      await app.closeWindow();
      await app.start();
      await hear(app.page);
      const again = async (name, args) => app.page.evaluate(([name, args]) => window.feresaShell.invoke(name, args), [name, args]);
      const [left] = await again("browser_downloads");
      if (left?.id !== fast.id || left.state !== "paused" || left.received === 0) fail(`after the restart there is ${JSON.stringify(left)}`);
      await again("browser_download_act", { id: fast.id, action: "resume" });
      await when("the whole file", async () => (await app.page.evaluate(() => window.downs.at(-1)?.state)) === "done", 30_000);
      if (!readFileSync(fast.path).equals(BIG)) fail("the file is not what was sent");
      if ((await again("browser_downloads")).length !== 0) fail("it is still in the list of the unfinished");
      await again("browser_forget_downloads");
      says("after a restart it goes on where it was, to the same bytes");
    });
  } finally {
    web.close();
  }
}
