// An update that replaces the window while a web page holds what cannot be handed over leaves the pages in the window from
// before, which lies over the new one and shows nothing but the page. They come over once they hold nothing.

import { appendFileSync, existsSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { chromium, coreFile, DESKTOP, freePort, patient, processes, running, sleep, stamp, start, until } from "../../e2e-lib.mjs";
import { electronPage, fail, release } from "../app.mjs";
import { anotherProgram, pagesAt, withInstalled } from "../replaced.mjs";
import { place, SHOW, show, windowsOf } from "../windows.mjs";

const FORM = `<!doctype html><title>Form</title><style>body{height:5000px}</style><input id=name><input type=password id=secret>
<script>born = String(Math.random()); beats = 0; breaks = 0; const line = new EventSource("/line"); line.onmessage = () => beats++; line.onerror = () => breaks++;</script>`;

async function site() {
  const port = await freePort();
  const lines = new Set();
  const server = createServer((request, answer) => {
    const { url } = request;
    if (url === "/line") {
      answer.writeHead(200, { "content-type": "text/event-stream" });
      const beat = setInterval(() => answer.write("data: 1\n\n"), 200);
      lines.add(answer);
      return void answer.on("close", () => (clearInterval(beat), lines.delete(answer)));
    }
    const signIn = url === "/sign-in" ? { "set-cookie": "who=owner; Max-Age=86400" } : {};
    answer.writeHead(200, { "content-type": "text/html", ...signIn }).end(url === "/form" ? FORM : `<!doctype html><title>Page ${url.slice(1)}</title><input aria-label="Name"><p id=who>${request.headers.cookie ?? "nobody"}`);
  });
  await new Promise((done) => server.listen(port, "127.0.0.1", done));
  return { address: `http://127.0.0.1:${port}`, close: () => (server.closeAllConnections(), server.close()) };
}

const processOf = ({ dataDir }, build) =>
  processes(DESKTOP)
    .filter(({ path }) => path.toLowerCase().startsWith(join(dataDir, "window", build).toLowerCase() + "\\"))
    .sort((one, other) => one.created - other.created)[0]?.pid;

const UPDATED = /^(Updated, nothing was stopped|Feresa updated\.)$/;

const near = (one, other, by = 2) => one !== null && one.every((value, i) => Math.abs(value - other[i]) <= by);

/** A page with a typed password and an open connection, in a Feresa that is asked to put an update in. */
async function withPassword({ layout, app, begin }, web) {
  const { browser, page, port } = await begin();
  await app.newSession();
  await app.say("say hello");
  await page.getByRole("button", { name: "Stop", exact: true }).waitFor({ state: "hidden" });
  await sleep(1_000);
  await app.visit(`${web.address}/sign-in`, "Page sign-in");
  await app.visit(`${web.address}/form`, "Form");
  const pages = pagesAt(port);
  await pages.type("/form", "#name", "half a name");
  await pages.type("/form", "#secret", "hush");
  const own = () => pages.run("/form", "JSON.stringify({ born, breaks, name: document.querySelector('#name').value, secret: secret.value })");
  const wanted = await own();
  if (!wanted.includes('"hush"') || !wanted.includes("half a name")) fail(`the page did not start as it should: ${wanted}`);
  const old = processOf(layout, "before");
  layout.started.add(old);
  /** The page is the very one from before, and its connection goes on. */
  const isSame = async (when) => {
    if (!running(old)) fail(`${when}: the window with the page is gone`);
    const now = await own();
    if (now !== wanted) fail(`${when}: the page is ${now}, and was ${wanted}`);
    const beats = await pages.run("/form", "beats");
    await until(`${when}: the connection to go on`, 5_000, async () => (await pages.run("/form", "beats")) > beats + 2);
  };
  return { browser, page, port, pages, old, isSame };
}

async function lives(web, says) {
  await withInstalled("beside", async (installed) => {
    const { layout, app, stage } = installed;
    const { browser: first, pages, old, isSame } = await withPassword(installed, web);
    await app.page.getByRole("button", { name: "Full screen", exact: true }).click();
    const staged = Date.now();
    stage("after", anotherProgram);
    await until("the update to go in by itself", 90_000, async () => processOf(layout, "after") !== undefined, 1_000);
    const { browser, page, port } = await electronPage(layout, staged);
    app.page = page;
    page.setDefaultTimeout(patient(10_000));
    await page.getByRole("tab", { name: "Form", selected: true }).waitFor({ timeout: patient(30_000) });
    const pid = await until("the new window's program", 10_000, async () => processOf(layout, "after"));
    layout.started.add(pid);
    const oldWindow = () => windowsOf(old)[0];
    const own = windowsOf(pid)[0].handle;
    await until("the older window to belong to the new one", 20_000, async () => oldWindow().owner === own);
    await isSame("after the update");
    says("a page with a typed password and an open connection goes on through an update that replaces the window");

    const scale = await page.evaluate("devicePixelRatio");
    const boxOf = async (locator) => {
      const { x, y, width, height } = await locator.boundingBox();
      return [x, y, width, height].map((value) => Math.round(value * scale));
    };
    const area = page.locator(".page-area");
    const lies = async (when) => {
      let seen;
      const does = async () => {
        const [over, under, wanted] = [oldWindow(), windowsOf(pid)[0], await boxOf(area)];
        seen = JSON.stringify({ over, under, wanted });
        return over.visible && over.cloaked === 0 && over.order < under.order && near(over.client, under.client, 1) && near(over.shape, wanted);
      };
      await until(`${when}: the page's window to lie over its place`, 10_000, does).catch((error) => fail(`${error.message}: ${seen}`));
    };
    const exit = page.getByRole("button", { name: "Exit full screen" });
    await page.mouse.move(400, 400);
    // Longer than the way out shows over a page that lets the pointer through.
    await sleep(4_000);
    const [ex, ey, ew, eh] = await boxOf(exit);
    const [full] = windowsOf(old, [[ex + ew / 2, ey + eh / 2], [ex + ew / 2, ey + eh + 40]]);
    if (!near(full.shape, [0, 0, full.client[2], full.client[3]])) fail(`the page does not fill the window: ${JSON.stringify(full)}`);
    if (ey < 0 || full.shows[0] || !full.shows[1]) fail(`the way out of full screen does not show: ${JSON.stringify([ey, full.shows])}`);
    await exit.click();
    await lies("after the update");
    says("it fills the window as it did before the update, with the way out in sight");

    await page.getByRole("button", { name: "New tab", exact: true }).click();
    const menu = page.getByRole("menu").first();
    await menu.waitFor();
    const [x, y, width, height] = await boxOf(menu);
    const [left, top, wide, high] = await boxOf(area);
    const over = [Math.max(x, left) + 20, Math.max(y, top) + 20];
    if (over[0] > Math.min(x + width, left + wide) || over[1] > Math.min(y + height, top + high)) fail("the menu does not lie over the page, so this proves nothing");
    await until("a hole for the menu", 5_000, async () => {
      const [{ shows }] = windowsOf(old, [over, [left + wide - 40, top + high - 40]]);
      return !shows[0] && shows[1];
    });
    await page.keyboard.press("Escape");
    await until("the hole to close", 5_000, async () => windowsOf(old, [over])[0].shows[0]);

    await page.getByRole("tab", { name: "Chat" }).or(page.getByRole("tab").first()).first().click();
    await until("the page's window to hide behind the chat", 5_000, async () => oldWindow().cloaked !== 0);
    await page.getByRole("tab", { name: "Form" }).click();
    await lies("back from the chat");
    says("its window lies over the page's place, makes room for a menu and hides behind a chat");

    const [{ client }] = windowsOf(pid);
    place(own, [client[0] - 60, client[1] + 40, 1900, 1100], true);
    await lies("maximized");
    place(own, [client[0] + 60, client[1] + 40, 1010, 690]);
    await lies("at another size");
    show(own, SHOW.minimized);
    await until("the page's window to go with the new one", 5_000, async () => (({ visible, minimized, cloaked }) => !visible || minimized || cloaked !== 0)(oldWindow()));
    show(own, SHOW.back);
    await lies("back from the taskbar");
    await isSame("after all that");
    says("it goes along when the window moves, changes its size, or is maximized or minimized");

    await app.visit(`${web.address}/two`, "Page two");
    if (!(await pages.addresses()).some((url) => url.endsWith("/two"))) fail("a new page did not open beside the others");
    await lies("a new page");
    await page.getByRole("tab", { name: "Form" }).click();
    await lies("the first page again");

    await page.getByRole("tab").first().click();
    await app.say([`use browser_open ${JSON.stringify({ url: `${web.address}/for-claude` })}`, 'use browser_act {"action":"type","at":"e1","text":"Ada"}'].join("\n"));
    await until("Claude's text in a page beside the others", 30_000, async () => (await pages.addresses()).some((url) => url.endsWith("/for-claude")) && (await pages.run("/for-claude", "document.querySelector('input').value")) === "Ada");
    await page.getByRole("button", { name: "Stop", exact: true }).waitFor({ state: "hidden", timeout: patient(30_000) });
    says("Claude opens a page there and types in it");

    await page.getByRole("tab", { name: "Form" }).click();
    await lies("the first page after Claude's");
    await page.getByRole("button", { name: "Add project" }).click();
    const dialog = page.getByRole("dialog").first();
    await dialog.waitFor();
    const [dx, dy, dw, dh] = await boxOf(dialog);
    await until("the page to give way to a dialog", 5_000, async () => {
      const [{ cloaked, shows }] = windowsOf(old, [[dx + dw / 2, dy + dh / 2]]);
      return cloaked !== 0 || !shows[0];
    });
    await page.keyboard.press("Escape");
    await dialog.waitFor({ state: "hidden" });
    await lies("after the dialog");

    const core = coreFile(layout).pid;
    stage("later", (folder) => {
      anotherProgram(folder);
      appendFileSync(join(folder, "code", "code.cjs"), "\n// later");
    });
    const theLater = stamp(join(layout.updateDir, DESKTOP)).sha256;
    await until("an update inside the window", 90_000, async () => stamp(join(layout.install, DESKTOP)).sha256 === theLater && !existsSync(layout.updateDir), 1_000);
    await sleep(2_000);
    if (!running(pid) || coreFile(layout).pid !== core) fail("the update did not go into the window");
    await isSame("after an update inside the window");
    await page.getByRole("tab").first().click();
    await until("the page's window to hide for the new interface", 5_000, async () => oldWindow().cloaked !== 0);
    await page.getByRole("tab", { name: "Form" }).click();
    await lies("after an update inside the window");
    says("a second update goes into the new window, and the page still goes on in the older one");

    // The pages may come over now, but not under the owner's eyes.
    await pages.run("/form", "secret.value = ''; secret.dispatchEvent(new Event('input', { bubbles: true })); 0");
    await sleep(5_000);
    if (!running(old)) fail("the page came over while it was in front");
    await page.getByRole("tab").first().click();
    await first.close().catch(() => {});
    await until("the older window to end", 30_000, async () => !running(old));
    await page.getByRole("tab", { name: "Form" }).click();
    const now = pagesAt(port);
    await until("the page in the new window", 20_000, async () => (await now.run("/form", "document.querySelector('#name').value")) === "half a name");
    const files = join(layout.dataDir, "electron-2");
    await until("the older window's folder to go", 10_000, async () => !existsSync(join(layout.dataDir, "electron")));
    if (readFileSync(join(layout.dataDir, "electron-now"), "utf8") !== JSON.stringify({ folder: "electron-2" })) fail("the next start does not know its folder");
    if (!existsSync(join(files, "Partitions", "pages"))) fail("the pages' files did not come over");
    const signedIn = async (at) => {
      await app.visit(`${web.address}/again`, "Page again");
      const who = await at.run("/again", "who.textContent");
      if (who !== "who=owner") fail(`the site knows ${who}`);
    };
    await signedIn(now);
    says("once it holds nothing and is not in front it comes over with its words, and the sign-ins with it");

    await page.evaluate(() => void feresaShell.invoke("exit_app"));
    await browser.close().catch(() => {});
    await until("Feresa to quit", 20_000, async () => !running(pid));
    const again = Date.now();
    start(layout, { FERESA_CLAUDE_EXE: join(release, "feresa-fake-claude.exe"), FERESA_LINK_LOOPBACK: "1", FERESA_PHONE_NET: "off" });
    const later = await electronPage(layout, again);
    app.page = later.page;
    await later.page.getByRole("tab", { name: "Page again" }).first().waitFor({ timeout: patient(30_000) });
    await later.page.getByRole("tab", { name: "Page two" }).click();
    await signedIn(pagesAt(later.port));
    await later.browser.close().catch(() => {});
    says("the next start is signed in too");
  });
}

/** A new window that cannot start leaves everything with the one that runs. */
async function fails(web, says) {
  await withInstalled("beside-fails", async (installed) => {
    const { page, isSame, browser } = await withPassword(installed, web);
    installed.stage("after", (app) => writeFileSync(join(app, "main.cjs"), "process.exit(1);\n"));
    await until("Feresa to say that it failed", 90_000, async () => (await page.getByText(/did not|could not|closed before/i).count()) > 0);
    await isSame("after an update that failed");
    const [window] = windowsOf(processOf(installed.layout, "before"));
    if (window.owner !== 0 || window.shape !== null || window.cloaked !== 0) fail(`the window is not whole any more: ${JSON.stringify(window)}`);
    await page.getByRole("tab").first().click();
    await page.getByRole("textbox", { name: "Message" }).waitFor();
    await browser.close().catch(() => {});
    says("a new window that does not start leaves the page and Feresa as they were");
  });
}

/** Its page has loaded, and it then needs `ms` more to take over, or until the file `go` is there. */
const slowBy = (ms, go = "") => (folder) => {
  anotherProgram(folder);
  const code = join(folder, "code", "code.cjs");
  const all = readFileSync(code, "utf8");
  const slow = all.replaceAll(/[\w$.]+\.showInPlace\(/g, (found) => `await new Promise((done) => { const end = Date.now() + ${ms}; const look = () => (Date.now() > end || process.getBuiltinModule("node:fs").existsSync(${JSON.stringify(go)}) ? done() : setTimeout(look, 50)); look(); }),${found}`);
  if (slow === all) fail("the new window would not be slow, so this proves nothing");
  writeFileSync(code, slow);
};

/** The older window has given up on a new one that still starts, and `feresa.exe` is gone. */
async function late(web, says) {
  await withInstalled("beside-late", async (installed) => {
    const { layout } = installed;
    const { page, isSame, browser } = await withPassword(installed, web);
    const staged = Date.now();
    installed.stage("after", slowBy(60_000));
    await until("the new window's program", 90_000, async () => processOf(layout, "after") !== undefined, 200);
    const next = await electronPage(layout, staged);
    await next.page.locator(".sidebar-top").waitFor({ timeout: patient(30_000) });
    const pid = processOf(layout, "after");
    layout.started.add(pid);
    await next.browser.close().catch(() => {});
    const own = join(layout.install, DESKTOP).toLowerCase();
    const starters = processes(DESKTOP).filter(({ path }) => path.toLowerCase() === own);
    if (starters.length !== 1) fail(`${starters.length} programs start the new window`);
    process.kill(starters[0].pid);
    await until("the new window to end", 10_000, async () => !running(pid), 200);
    await until("Feresa to say that it failed", 30_000, async () => (await page.getByText(/closed before it showed/i).count()) > 0);
    await isSame("after an update that was given up");
    await browser.close().catch(() => {});
    says("a new window that is still starting ends by itself once the older one has given up on it");
  });
}

/** Longer than the half minute that a window without pages gets. */
async function slow(web, says) {
  await withInstalled("beside-slow", async (installed) => {
    const { layout } = installed;
    const { page, isSame, old, browser } = await withPassword(installed, web);
    const staged = Date.now();
    installed.stage("after", slowBy(40_000));
    await until("the new window's program", 90_000, async () => processOf(layout, "after") !== undefined, 200);
    const began = Date.now();
    const pid = processOf(layout, "after");
    layout.started.add(pid);
    await until("the new window to take over", 90_000, async () => windowsOf(old)[0].owner !== 0, 500).catch(async (error) => fail(`${error.message}: ${await page.locator(".app-notices").innerText().catch(() => "")}`));
    const took = Date.now() - began;
    if (took < 35_000) fail(`it took over after ${took} ms, so this proves nothing`);
    const next = await electronPage(layout, staged);
    installed.app.page = next.page;
    await next.page.getByRole("tab", { name: "Form", selected: true }).waitFor({ timeout: patient(10_000) });
    await isSame("after a slow update");
    await Promise.all([browser, next.browser].map((one) => one.close().catch(() => {})));
    says(`a new window that needs ${Math.round(took / 1000)} seconds still takes over`);
  });
}

/** The older interface ends by itself while the new window starts, and loads again until that one has taken over. */
async function crashesMeanwhile(web, says) {
  await withInstalled("beside-crash-meanwhile", async (installed) => {
    const { layout, app } = installed;
    const { page: first, browser, old, port } = await withPassword(installed, web);
    const staged = Date.now();
    const go = join(layout.scratch, "go");
    installed.stage("after", slowBy(40_000, go));
    await until("the new window's program", 90_000, async () => processOf(layout, "after") !== undefined, 200);
    layout.started.add(processOf(layout, "after"));
    const next = await electronPage(layout, staged);
    // It goes by itself after 5 seconds, also in a window that nobody sees yet, as this line makes the page think it has the focus.
    await next.page.getByText(UPDATED).waitFor({ timeout: patient(30_000) });
    void (await first.context().newCDPSession(first)).send("Page.crash").catch(() => {});
    await sleep(1_000);
    await browser.close().catch(() => {});
    const again = await until("the older interface's line", 15_000, () => chromium.connectOverCDP(`http://127.0.0.1:${port}`));
    const back = await until("the older interface", 15_000, async () => again.contexts().flatMap((context) => context.pages()).find((one) => one.url() === "feresa://app/"));
    await back.locator(".sidebar-top").waitFor({ timeout: patient(15_000) });
    await sleep(2_000);
    if (windowsOf(old)[0].owner !== 0) fail("the new window has taken over already, so this proves nothing");
    if ((await back.evaluate(() => localStorage.getItem("feresa.handover"))) === null) fail("the older interface took what is for the new window");
    if ((await back.getByText(UPDATED).count()) > 0) fail("the older interface says that it updated");
    await again.close().catch(() => {});
    writeFileSync(go, "");
    await until("the new window to take over", 60_000, async () => windowsOf(old)[0]?.owner !== 0, 200);
    app.page = next.page;
    await next.page.locator(".sidebar-top").waitFor({ timeout: patient(10_000) });
    await next.browser.close().catch(() => {});
    says("an older interface that ends and loads again meanwhile says nothing of the update, and the new window does");
  });
}

/** The process of one of the two interfaces ends: the page's tab stays, and its page opens in the new window. */
const crashes = (name, isOlder) => async (web, says) => {
  await withInstalled(name, async (installed) => {
    const { layout, app } = installed;
    const { page: first, browser, old } = await withPassword(installed, web);
    const staged = Date.now();
    installed.stage("after", anotherProgram);
    await until("the update to go in by itself", 90_000, async () => processOf(layout, "after") !== undefined, 1_000);
    const next = await electronPage(layout, staged);
    app.page = next.page;
    await next.page.getByRole("tab", { name: "Form", selected: true }).waitFor({ timeout: patient(30_000) });
    layout.started.add(processOf(layout, "after"));
    await until("the older window to belong to the new one", 20_000, async () => windowsOf(old)[0].owner !== 0);
    await sleep(2_000);
    const ending = isOlder ? first : next.page;
    void (await ending.context().newCDPSession(ending)).send("Page.crash").catch(() => {});
    await until("the older window to end", 30_000, async () => !running(old));
    await Promise.all([browser, next.browser].map((one) => one.close().catch(() => {})));
    const { browser: again, page } = await electronPage(layout, staged);
    app.page = page;
    await page.getByRole("tab", { name: "Form" }).click({ timeout: patient(20_000) });
    const pages = pagesAt(next.port);
    await until("the page in the new window", 20_000, async () => (await pages.addresses()).some((url) => url.endsWith("/form")));
    // Its process ends with the older interface's, before it can be asked for anything.
    if (!isOlder) await until("what was typed in it", 20_000, async () => (await pages.run("/form", "document.querySelector('#name').value")) === "half a name");
    await again.close().catch(() => {});
    says(`when the ${isOlder ? "older" : "new"} window's interface ends, the page opens in the new window${isOlder ? "" : " with its words"}`);
  });
};

/** The owner types on in the chat while the new window comes, which waits for one of the `pauses` or does without. */
const types = (name, pauses) => async (web, says) => {
  await withInstalled(name, async (installed) => {
    const { layout, stage } = installed;
    const { page, isSame } = await withPassword(installed, web);
    await page.getByRole("tab").first().click();
    const box = page.getByRole("textbox", { name: "Message" });
    await box.fill("Before. ");
    await sleep(1_000);
    const staged = Date.now();
    stage("after", anotherProgram);
    // Typing holds back the update, so it begins only once the new window has started, which makes this folder.
    await until("the update to go in by itself", 90_000, async () => existsSync(join(layout.dataDir, "electron-2")), 20);
    // The box has the keyboard since it was filled. On a busy PC it can be gone by now, and the keys then go to the new window.
    let [sent, taken, before] = ["Before. ", 0, 0];
    const isTaken = () => page.evaluate(() => feresaInterface.pages !== undefined);
    const text = "every letter of this has to arrive, in its order; ";
    for (let i = 0; taken < 30; i++) {
      if (i > 1_500) fail("the new window did not take over from one that is typed in");
      await page.evaluate((key) => feresaShell.invoke("dev_press", { key }), text[i % text.length]);
      sent += text[i % text.length];
      if (taken > 0 || (await isTaken())) taken++;
      else before++;
      await sleep(pauses && i % 25 === 24 ? 600 : 40);
    }
    layout.started.add(processOf(layout, "after"));
    const next = await electronPage(layout, staged);
    installed.app.page = next.page;
    const now = next.page.getByRole("textbox", { name: "Message" });
    let has;
    await until("all that was typed to be in the new window", 10_000, async () => (has = await now.inputValue()) === sent).catch(() => fail(`typed ${JSON.stringify(sent)}, and the new window has ${JSON.stringify(has)}`));
    await isSame("after an update during typing");
    await next.browser.close().catch(() => {});
    says(`all ${sent.length} letters typed ${pauses ? "" : "without a pause "}in the chat while the new window came are in it, in their order, ${before} of them from before it took over`);
  });
};

/** The new window dies when nothing but the pages is left in the older one. */
async function dies(web, says) {
  await withInstalled("beside-dies", async (installed) => {
    const { layout, app } = installed;
    const { browser, old } = await withPassword(installed, web);
    const staged = Date.now();
    installed.stage("after", (folder) => {
      anotherProgram(folder);
      const code = join(folder, "code", "code.cjs");
      const all = readFileSync(code, "utf8");
      const dying = all.replaceAll(".signalReady(", ".signalReady(process.exit(1),");
      if (dying === all) fail("the new window would not die, so this proves nothing");
      writeFileSync(code, dying);
    });
    await until("the older window to end", 90_000, async () => !running(old), 200);
    await browser.close().catch(() => {});
    const back = await until("Feresa from before the update to start again", 30_000, async () => processOf(layout, "before"));
    layout.started.add(back);
    const next = await electronPage(layout, staged);
    app.page = next.page;
    await next.page.getByRole("tab", { name: "Form" }).waitFor({ timeout: patient(30_000) });
    await app.visit(`${web.address}/again`, "Page again");
    const who = await pagesAt(next.port).run("/again", "who.textContent");
    if (who !== "who=owner") fail(`the site knows ${who}`);
    await next.browser.close().catch(() => {});
    says("when the new window dies just after it took over, Feresa from before starts again, signed in");
  });
}

const withSite = (check) => async (says) => {
  const web = await site();
  try {
    await check(web, says);
  } finally {
    web.close();
  }
};

export const parts = { lives: withSite(lives), fails: withSite(fails), typesOn: withSite(types("beside-types", true)), typesFast: withSite(types("beside-fast", false)), late: withSite(late), slow: withSite(slow), crashesMeanwhile: withSite(crashesMeanwhile), crashesOlder: withSite(crashes("beside-crash-older", true)), crashesNew: withSite(crashes("beside-crash-new", false)), dies: withSite(dies) };
