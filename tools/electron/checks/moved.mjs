// The first start beside what the window before Electron left: the settings, drafts, what a site stored and its sign-in
// are there, also when no page was opened in it.

import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { join } from "node:path";
import { freePort, patient, repo } from "../../e2e-lib.mjs";
import { fail, packed, withApp } from "../app.mjs";
import { quit, startWithMain } from "../main.mjs";

const electron = createRequire(join(repo, "apps", "desktop", "package.json"))("electron");

async function leftIn(profile, address, script) {
  const env = { ...process.env, LEFT: JSON.stringify({ profile, address, script: `(${script})()` }) };
  const left = spawn(electron, [join(import.meta.dirname, "..", "old-window.cjs")], { env, stdio: "ignore", timeout: patient(30_000) });
  const [status] = await once(left, "exit");
  if (status !== 0) fail(`nothing was left in ${profile}`);
}

/** Runs in the old interface's page. */
async function settingAndDraft() {
  localStorage.setItem("feresa.check", "kept");
  const db = await new Promise((resolve) => {
    const request = indexedDB.open("feresa-drafts", 2);
    request.onupgradeneeded = () => ["images", "files"].forEach((name) => request.result.createObjectStore(name));
    request.onsuccess = () => resolve(request.result);
  });
  await new Promise((resolve) => {
    const work = db.transaction("images", "readwrite");
    work.objectStore("images").put([{ media_type: "image/png", data_base64: "aGk=", name: "kite.png" }], "draft-check");
    work.oncomplete = resolve;
  });
  db.close();
}

/** Runs in the interface. */
async function whatIsKept() {
  const db = await new Promise((resolve) => {
    const request = indexedDB.open("feresa-drafts", 2);
    request.onsuccess = () => resolve(request.result);
  });
  const images = await new Promise((resolve) => {
    const request = db.transaction("images").objectStore("images").get("draft-check");
    request.onsuccess = () => resolve(request.result);
  });
  db.close();
  return [localStorage.getItem("feresa.check"), images?.[0]?.data_base64].join();
}

export default async function check(says) {
  const sent = [];
  const server = createServer((request, response) => {
    if (request.url === "/favicon.ico") return response.writeHead(404).end();
    sent.push(request.headers.cookie ?? "");
    response.writeHead(200, { "content-type": "text/html" });
    response.end(`<!doctype html><title>?</title><script>
      document.title = "words " + localStorage.getItem("words");
    </script>`);
  });
  const port = await freePort();
  await new Promise((done) => server.listen(port, "127.0.0.1", done));
  const site = `http://127.0.0.1:${port}`;
  try {
    await withApp(async (app) => {
      const data = app.layout.dataDir;
      const cookie = { name: "dated", value: "1", domain: "127.0.0.1", path: "/", expires: Date.now() / 1000 + 86400, size: 6, httpOnly: false, secure: false, session: false };
      const save = `require(${JSON.stringify(join(packed, "resources", "app", "code", "feresa-shell.node"))}).signInsSave({ cookies: [${JSON.stringify(cookie)}] }, true).then((done) => process.exit(done ? 0 : 1))`;
      const env = { ...process.env, FERESA_DATA_DIR: data, FERESA_BACKUP_DIR: join(app.root, "backups") };
      if (spawnSync(process.execPath, ["-e", save], { env }).status !== 0) fail("no sign-in was left");
      await leftIn(join(data, "webview", "EBWebView", "Default"), "http://tauri.localhost/", settingAndDraft);
      await leftIn(join(data, "browser", "EBWebView", "Default"), `${site}/look`, () => localStorage.setItem("words", "kept"));

      const seen = sent.length;
      const main = await startWithMain(app);
      await app.addProject();
      await app.newSession();
      await app.say("hello");
      await app.page.locator(".chat-row").getByText("ok", { exact: true }).first().waitFor();
      const kept = await app.page.evaluate(whatIsKept);
      if (kept !== "kept,aGk=") fail(`of the settings and drafts there is "${kept}"`);
      await quit(app, main);
      if (sent.length !== seen) fail("the first start opened the page, so this proves nothing");
      await startWithMain(app);
      await app.page.getByRole("button", { name: "New tab", exact: true }).waitFor();
      await app.visit(`${site}/look`, "words kept");
      if (sent.at(-1) !== "dated=1") fail(`the page was sent "${sent.at(-1)}"`);
      says("settings, drafts, what a site stored and its sign-in come over from the window before, also when the first start opens no page");
    });
  } finally {
    server.close();
  }
}
