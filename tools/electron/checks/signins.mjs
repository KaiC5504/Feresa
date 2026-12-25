// What keeps the owner signed in on the pages: across restarts, from the files of the window before, from the second copy,
// and gone when it is cleared. It names cookies and never shows a value.

import { spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { freePort, sleep, until } from "../../e2e-lib.mjs";
import { fail, packed, withApp } from "../app.mjs";
import { quit, startWithMain } from "../main.mjs";

const SITE = "www.feresa-test.localhost";
const PUT_BACK = "Your sign-ins were put back from their backup.";
const SIGN_IN_AGAIN = "Some sites may ask you to sign in again.";

/** Runs in the main program: a tab opened again at the start can bring a notice before the check could listen in the window. */
const NOTICES = `globalThis.notices = []; electron.app.on("web-contents-created", (_, contents) => {
  const send = contents.send;
  contents.send = function (channel, event, payload) {
    if (event === "feresa://browser/notice") notices.push(payload);
    return send.apply(this, arguments);
  };
})`;

/** Tells which cookies each address was sent, by name. */
async function serveSignIns() {
  const sent = {};
  const server = createServer((request, response) => {
    const host = request.headers.host.split(":")[0];
    const names = (request.headers.cookie ?? "").split("; ").filter(Boolean).map((pair) => pair.split("=")[0]);
    sent[`${host}${request.url}`] = names.sort().join(" ");
    const made = {
      "/sign-in": ["a-deep=1; Path=/deep; HttpOnly", "b-dated=2; Max-Age=86400; Domain=feresa-test.localhost", "c-parent=3; Domain=feresa-test.localhost; SameSite=Lax"],
      "/other": ["d-other=4; Secure; SameSite=Strict"],
      "/framed": names.includes("p-framed") ? [] : ["p-framed=5; Secure; SameSite=None; Partitioned"],
    }[request.url];
    response.writeHead(200, { "content-type": "text/html", ...(made ? { "set-cookie": made } : {}) });
    const frame = request.url === "/sign-in" || request.url === "/deep" ? `<iframe src="http://localhost:${port}/framed"></iframe>` : "";
    response.end(`<!doctype html><title>${host}${request.url}</title>${frame}`);
  });
  const port = await freePort();
  await new Promise((done) => server.listen(port, "127.0.0.1", done));
  return { sent, at: (host, path) => `http://${host}:${port}${path}`, close: () => server.close() };
}

export default async function check(says) {
  const web = await serveSignIns();
  try {
    await withApp(async (app) => {
      const sessions = join(app.root, "data", "browser", "sign-ins.bin");
      const copy = join(app.root, "backups", "sign-ins.bin");
      const profile = join(app.root, "data", "electron", "Partitions", "pages");
      const native = join(packed, "resources", "app", "code", "feresa-shell.node");

      /** Runs the shell's own code outside of any window. */
      const shell = (root, script) => {
        const { stdout, stderr, status } = spawnSync(process.execPath, ["-e", `const shell = require(${JSON.stringify(native)}); (async () => { ${script} })()`], {
          env: { ...process.env, FERESA_DATA_DIR: join(root, "data"), FERESA_BACKUP_DIR: join(root, "backups") },
          encoding: "utf8",
        });
        if (status !== 0) fail(stderr);
        return stdout.trim();
      };
      let looks = 0;
      const namesIn = (file) => {
        if (!existsSync(file)) return "no file";
        const root = join(app.root, `look-${looks++}`);
        mkdirSync(join(root, "backups"), { recursive: true });
        copyFileSync(file, join(root, "backups", "sign-ins.bin"));
        return shell(root, `await shell.signInsFind(false); console.log(shell.signInsMissing(null).map(({ name }) => name).sort().join(" "))`);
      };

      let main;
      const notices = () => main("notices.join()");
      const start = async () => {
        main = await startWithMain(app, NOTICES);
      };
      const again = async (between = () => {}) => {
        await quit(app, main);
        between();
        await start();
      };
      /** The names a page at this address is sent. */
      const sentTo = async (host, path) => {
        delete web.sent[`${host}${path}`];
        await app.visit(web.at(host, path), `${host}${path}`);
        return web.sent[`${host}${path}`];
      };
      const expect = (what, got, wanted) => {
        if (got !== wanted) fail(`${what}: "${got}", not "${wanted}"`);
      };
      const signIn = async () => {
        await app.visit(web.at("localhost", "/other"), "localhost/other");
        await app.visit(web.at(SITE, "/sign-in"), `${SITE}/sign-in`);
      };
      const clear = (site) => app.page.evaluate((site) => feresaShell.invoke("browser_clear_cookies", { site }), site);

      // As the window before left them: those without an end date in one file, all of them in the second copy.
      const cookie = (name, more) => ({ name, value: "x", domain: SITE, path: "/", expires: -1, size: 2, httpOnly: true, secure: false, session: true, ...more });
      const left = [cookie("old-session"), cookie("old-dated", { session: false, expires: Date.now() / 1000 + 86400 })];
      shell(app.root, `if (!(await shell.signInsSave({ cookies: ${JSON.stringify(left)} }, true))) process.exit(1)`);
      expect("the first file", namesIn(sessions), "old-session");
      await start();
      await app.addProject();
      await app.newSession();
      await app.say("hello");
      await app.page.locator(".chat-row").getByText("ok", { exact: true }).first().waitFor();
      expect("a new window's first page is sent", await sentTo(SITE, "/first"), "old-dated old-session");
      expect("it says", await notices(), PUT_BACK);
      says("the first start beside such files signs in with them, before the first page loads");
      await clear(null);
      if (existsSync(sessions) || existsSync(copy)) fail("a file outlives clearing all");
      expect("after clearing all a page is sent", await sentTo(SITE, "/cleared"), "");
      says("clearing all takes the browser's and both files");

      await signIn();
      const made = Date.now();
      await until("the saved sign-ins", 6_000, async () => namesIn(sessions) === "a-deep c-parent d-other p-framed", 200);
      says(`a sign-in is on the disk ${Date.now() - made} ms later`);
      expect("a page inside another site is sent", await sentTo("localhost", "/framed-alone"), "d-other");

      const away = `${sessions}.away`;
      await again(() => renameSync(sessions, away));
      expect("without the file, a restart leaves", await sentTo(SITE, "/deep"), "b-dated");
      expect("and at the other site", await sentTo("localhost", "/alone"), "");
      await again(() => {
        rmSync(sessions, { force: true });
        renameSync(away, sessions);
      });
      delete web.sent["localhost/framed"];
      expect("with it, a restart leaves", await sentTo(SITE, "/deep"), "a-deep b-dated c-parent");
      await until("the page inside", 5_000, async () => web.sent["localhost/framed"] !== undefined, 50);
      expect("the page inside is sent", web.sent["localhost/framed"], "p-framed");
      expect("and that site by itself", await sentTo("localhost", "/alone"), "d-other");
      expect("it says", await notices(), "");
      says("every kind lasts through a restart, one of a site inside another too; without the file only the dated one does");

      // The copy is renewed at most every 30 minutes, so the first save after it was cleared has all but what came later.
      await quit(app, main);
      rmSync(copy, { force: true });
      await start();
      await sentTo(SITE, "/deep");
      await until("the second copy", 6_000, async () => namesIn(copy) === "a-deep b-dated c-parent d-other p-framed", 200);
      await again(() => {
        rmSync(profile, { recursive: true, maxRetries: 10, retryDelay: 200 });
        rmSync(sessions);
      });
      expect("from the second copy a page is sent", await sentTo(SITE, "/deep"), "a-deep b-dated c-parent");
      expect("it says", await notices(), PUT_BACK);
      if (!existsSync(join(app.root, "backups", "sign-ins.restoring"))) fail("nothing marks that they are still going back");
      says("with the browser's folder gone they come from the second copy, and the owner is told");

      await clear(web.at(SITE, "/"));
      expect("after clearing the site it is sent", await sentTo(SITE, "/deep"), "");
      expect("the other one", await sentTo("localhost", "/alone"), "d-other");
      if (/a-deep|b-dated|c-parent/.test(`${namesIn(sessions)} ${namesIn(copy)}`)) fail("a file still has the site's");
      const refused = await app.page.evaluate(() => feresaShell.invoke("browser_clear_cookies", { site: "no address" }).then(() => "", String));
      expect("what is no site", refused, "That is not the address of a site.");
      says("clearing a site takes all it is sent, at any path and from its parent, in the files too, and leaves the rest");

      await again(() => writeFileSync(sessions, "damaged"));
      await sentTo("localhost", "/alone");
      if (!(await notices()).includes(SIGN_IN_AGAIN)) fail(`with a damaged file it says "${await notices()}"`);
      expect("the damaged file", readFileSync(join(app.root, "data", "browser", "sign-ins.unreadable.bin"), "utf8"), "damaged");
      says("a damaged file is set aside and told");

      // No file and no hidden page: nothing of an earlier run opens it.
      await clear(null);
      await again();
      await signIn();
      await until("a first sign-in on the disk", 6_000, async () => namesIn(sessions) === "a-deep c-parent d-other p-framed", 200);
      says("a sign-in is kept too when there was none before it");

      await clear(null);
      await app.page.getByRole("button", { name: /^Close .*localhost/ }).evaluateAll((all) => all.forEach((one) => one.click()));
      const pages = `electron.webContents.getAllWebContents().filter((one) => one.session === electron.session.fromPartition("persist:pages"))`;
      await until("only the hidden page", 5_000, () => main(`${pages}.length === 1`), 50);
      await main(`${pages}[0].forcefullyCrashRenderer()`);
      await until("no page", 5_000, () => main(`${pages}.length === 0`), 50);
      await signIn();
      await until("a later sign-in on the disk", 6_000, async () => namesIn(sessions) === "a-deep c-parent d-other p-framed", 200);
      await again();
      expect("after a restart it is sent", await sentTo(SITE, "/deep"), "a-deep b-dated c-parent");
      says("and one made after every tab and the hidden page were gone");
      await sleep(0);
    });
  } finally {
    web.close();
  }
}
