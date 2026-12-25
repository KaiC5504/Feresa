// Fifty programs one after another in the window that runs leave nothing behind but their native modules.

import { rmSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { freePort, ps, sleep, until } from "../../e2e-lib.mjs";
import { fail, target, withApp } from "../app.mjs";
import { inPage, press, reachMain } from "../main-process.mjs";
import { forget, installFor, withProgram, writeProgram } from "../staging.mjs";

const HOME = `<!doctype html><title>Home</title><button id=open onclick="window.open('/other','sign','width=400,height=300')">Open</button><script>born = Math.random()</script>`;
const SWAPS = 50;
/** The first few still fill caches. */
const WARM = 8;
/** Windows never lets go of a native module, of which these are the unoptimised ones. */
const MB_EACH = 4;

/** How many listen to each thing that outlives a program. */
const listeners = (main) =>
  main((electron) => {
    const { app, screen, session, webContents, BrowserWindow } = electron;
    const count = (of) => of.eventNames().reduce((sum, name) => sum + of.listenerCount(name), 0);
    const all = { app: count(app), screen: count(screen), window: count(BrowserWindow.getAllWindows()[0]), session: count(session.fromPartition("persist:pages")), process: count(process) };
    for (const one of webContents.getAllWebContents()) all[`${one.id} ${one.getType()}`] = count(one) + count(one.debugger);
    return all;
  });

export default async function check(says) {
  const port = await freePort();
  const server = createServer((_, answer) => answer.writeHead(200, { "content-type": "text/html" }).end(HOME));
  await new Promise((done) => server.listen(port, "127.0.0.1", done));
  const home = `http://127.0.0.1:${port}/`;
  const many = join(target, `programs-${process.pid}`);
  try {
    await withApp(async (app) => {
      const { stage } = installFor(app);
      const main = await reachMain(app);
      await app.start();
      const { page } = app;
      const { pid } = app.window;
      const call = (name, args) => page.evaluate(([name, args]) => window.feresaShell.invoke(name, args), [name, args]);
      await app.addProject();
      await app.newSession();
      await app.say("hello");
      await page.locator(".chat-row").getByText("ok", { exact: true }).waitFor();
      await page.evaluate(() => {
        window.told = {};
        window.feresaShell.listen("feresa://browser/state", (state) => (window.told[state.id] = state));
      });
      await app.visit(home, "Home");
      await press(main, home, "#open");
      await until("the pop-up", 10_000, () => main((electron) => globalThis.pageAt("/other")?.getTitle() === "Home"));
      const { id } = await until("the pop-up's name", 5_000, () => page.evaluate(() => Object.values(window.told).find(({ url }) => url.endsWith("/other"))));
      await call("browser_use", { id, task: { tool: "read" } });
      await call("browser_tools", { id, level: "all" });
      const born = () => Promise.all([home, "/other"].map((at) => inPage(main, at, "born")));
      const before = await born();
      stage(withProgram("first"));
      await until("the first program", 60_000, () => main(() => globalThis.programIs === "first"), 50);
      await until("the update's end", 20_000, () => page.evaluate(() => globalThis.feresaInterface.swaps === undefined), 50);

      const measure = async () => {
        await main(() => globalThis.gc?.());
        const [threads, handles, bytes] = ps(`$p = Get-Process -Id ${pid}; "$($p.Threads.Count) $($p.HandleCount) $($p.PrivateMemorySize64)"`).trim().split(" ").map(Number);
        return { listeners: await listeners(main), threads, handles, mb: Math.round(bytes / 1024 / 1024) };
      };
      const swap = async (n) => {
        const folder = join(many, String(n));
        writeProgram(folder, `many ${n}`);
        await main((electron, folder) => globalThis.programStarter.swap(folder), folder);
        await call("update_taken_in", { shows: true });
      };
      for (let n = 0; n < WARM; n++) await swap(n);
      await sleep(3_000);
      const warm = await measure();
      for (let n = WARM; n < WARM + SWAPS; n++) await swap(n);
      // What a program still finishes after its end is over by then.
      await sleep(3_000);
      const end = await measure();
      if (JSON.stringify(await born()) !== JSON.stringify(before)) fail("a page was loaded again");
      const told = `threads ${warm.threads} to ${end.threads}, handles ${warm.handles} to ${end.handles}, ${warm.mb} to ${end.mb} MB`;
      const left = [];
      const [was, is] = [warm.listeners, end.listeners].map((all) => JSON.stringify(all));
      if (was !== is) left.push(`listeners: ${was} became ${is}`);
      if (end.threads - warm.threads > SWAPS / 5) left.push("threads");
      if (end.handles - warm.handles > SWAPS * 2) left.push("handles");
      if (end.mb - warm.mb > SWAPS * MB_EACH) left.push("memory");
      if (left.length > 0) fail(`${SWAPS} programs left something behind: ${left.join(", ")}. ${told}`);
      says(`after ${SWAPS} programs as many listen as before; ${told}`);
    });
  } finally {
    server.close();
    forget(["first"]);
    rmSync(many, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 });
  }
}
