// The first starts beside what today's window left: what a site stored and its sign-in are there, also when no page
// was opened in the first one.

import { createServer } from "node:http";
import { join } from "node:path";
import { readFileSync } from "node:fs";
import { freePort, sleep, until } from "../../e2e-lib.mjs";
import { App, fail, withApp } from "../app.mjs";
import { quit, startWithMain } from "../main.mjs";

export default async function check(says) {
  const sent = [];
  const server = createServer((request, response) => {
    if (request.url === "/favicon.ico") return response.writeHead(404).end();
    sent.push(request.headers.cookie ?? "");
    response.writeHead(200, { "content-type": "text/html", ...(request.url === "/store" ? { "set-cookie": "dated=1; Max-Age=86400" } : {}) });
    response.end(`<!doctype html><title>?</title><script>
      if (location.pathname === "/store") localStorage.setItem("words", "kept");
      document.title = "words " + localStorage.getItem("words");
    </script>`);
  });
  const port = await freePort();
  await new Promise((done) => server.listen(port, "127.0.0.1", done));
  const site = `http://127.0.0.1:${port}`;
  try {
    await withApp("electron", async (app) => {
      const before = new App("tauri", app.root);
      try {
        await before.start();
        await before.addProject();
        await before.newSession();
        await before.say("hello");
        await before.page.locator(".chat-row").getByText("ok", { exact: true }).first().waitFor();
        await before.visit(`${site}/store`, "words kept");
        await until("the second copy of the sign-ins", 15_000, async () => readFileSync(join(app.root, "backups", "sign-ins.bin")).length > 0, 200);
        // Chromium writes what a page stored a few seconds later.
        await sleep(7_000);
        await before.page.getByRole("button", { name: "Close words kept" }).click();
        await sleep(500);
      } finally {
        await before.closeWindow();
      }

      const seen = sent.length;
      await quit(app, await startWithMain(app));
      if (sent.length !== seen) fail("the first start opened the page, so this proves nothing");
      await startWithMain(app);
      await app.page.getByRole("button", { name: "New tab", exact: true }).waitFor();
      await app.visit(`${site}/look`, "words kept");
      if (sent.at(-1) !== "dated=1") fail(`the page was sent "${sent.at(-1)}"`);
      says("what a site stored and its sign-in come over from today's window, also when the first start opens no page");
    });
  } finally {
    server.close();
  }
}
