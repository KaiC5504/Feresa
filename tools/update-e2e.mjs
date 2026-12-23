// End-to-end check of both in-app update kinds on Feresa Dev, in scratch folders.
//
//   node tools/update-e2e.mjs [--no-build]
//
// Builds the debug app into target\next (tools/update.ps1 -Dev), installs it into a scratch
// folder, starts it with a scratch data folder and FERESA_NO_FOCUS=1, then:
//   1. opens two pages from links in a chat and types in one, stages a build whose window differs,
//      and whose helper program too when the build has one, and checks that it waits for the text;
//      once that is gone it puts itself in without a click (the window is out of focus). The new
//      window kept the page's storage and the tabs, whose pages load when they are looked at, and
//      said "Updated, nothing was stopped", the core kept running, the helper's file was swapped,
//      and the pages go with their session;
//   2. stages a build whose core differs too, clicks Update, confirms "Update and restart", and
//      checks the data was backed up, both were replaced and the new window reached the new core;
//   3. quits, stages a build whose window differs and starts Feresa: it puts itself in, unasked;
//   4. quits, stages a build whose core differs too and starts Feresa: it is offered as one that
//      stops nothing, and hands over once Update is clicked.
// It only ever stops processes it started, by pid.

import { existsSync, mkdirSync, readdirSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import {
  answered,
  attach,
  BUILT,
  buildDev,
  buildFakeClaude,
  cleanUp,
  clickUpdate,
  CORE,
  Core,
  coreFile,
  FAKE,
  HELPER,
  helperFile,
  installDev,
  launch,
  leave,
  processes,
  running,
  scratchLayout,
  sleep,
  stage,
  stamp,
  until,
  windowOf,
} from "./e2e-lib.mjs";

const layout = scratchLayout("feresa-update-e2e-");
const withFake = { FERESA_CLAUDE_EXE: FAKE };
const { install, backupDir, updateDir, started } = layout;

const log = (line) => console.log(`[update-e2e] ${line}`);

/** The helper before the update, which keeps running from its renamed file. */
let firstHelper;

/** A helper an update left running from its old file keeps that file until it exits. */
const leftoverGone = (file) =>
  !existsSync(join(install, file)) || (file === "feresa-helper.old.exe" && firstHelper !== undefined && running(firstHelper));

/** Shows in the list of every window after the first one, which starts with nothing. */
const PROJECT = "Harbor";

let browser;

/** Quits this run's Feresa, stages a build and starts Feresa again with it waiting. */
async function startWithStaged(window, change) {
  const pids = [window, coreFile(layout).pid, helperFile(layout).pid];
  const core = await Core.open(layout);
  leave(browser);
  process.kill(window);
  await core.request("core.shutdown", {});
  await until("Feresa to quit", 30_000, async () => pids.every((pid) => !running(pid)));
  stage(layout, change);
  return launch(layout, withFake);
}

/** The window that took over, with its page, once `old` has gone. */
async function nextWindow(old) {
  await until("the old window to exit", 30_000, async () => !running(old));
  leave(browser);
  const attached = await attach(layout, PROJECT);
  browser = attached.browser;
  const next = windowOf(layout);
  started.add(next.pid);
  await attached.page.getByRole("status").getByText("Updated, nothing was stopped", { exact: true }).waitFor({ timeout: 10_000 });
  return next.pid;
}

const site = createServer(({ url }, response) => {
  response.writeHead(200, { "content-type": "text/html" });
  response.end(`<!doctype html><title>${url.slice(1)}</title><input style="position:absolute;left:20px;top:20px">`);
});
await new Promise((done) => site.listen(0, "127.0.0.1", done));

const tab = (page, name) => page.getByRole("tab", { name });
const tabs = (page) => page.getByRole("tab").allInnerTexts();

/** Presses the field of the page in front and does `work` with the keyboard there. */
async function inTheField(page, work) {
  // Until the page is drawn a press goes to nothing.
  await sleep(500);
  const { x, y } = await page.locator(".web-page.is-front").boundingBox();
  await page.mouse.click(x + 30, y + 30);
  await work(page.keyboard);
}

async function deleteSession(page) {
  await page.getByRole("option").first().click({ button: "right" });
  await page.getByRole("menuitem", { name: "Delete session" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Delete session" }).click();
}

/** Two pages opened from a chat, the first with a word typed in it and not sent. */
async function openPages(page) {
  const project = join(layout.scratch, PROJECT);
  mkdirSync(project);
  const core = await Core.open(layout);
  await core.request("project.add", { path: project });
  core.close();
  await page.getByRole("button", { name: /^New session in / }).first().click();
  const at = `http://127.0.0.1:${site.address().port}`;
  await page.getByRole("textbox", { name: "Message" }).fill(`say See [one page](${at}/first) and [another](${at}/second)`);
  await page.getByRole("button", { name: "Send" }).click();
  for (const [link, title] of [["one page", "first"], ["another", "second"]]) {
    await page.getByRole("tab").first().click();
    await page.locator(".assistant a", { hasText: link }).click();
    await page.getByRole("tab", { name: title, exact: true, selected: true }).waitFor();
    if (title === "first") await inTheField(page, (keyboard) => keyboard.type("half done"));
  }
  await page.getByRole("tab").first().click();
}

let failed = false;
try {
  // `--no-build` takes the programs last built into target\next as they are.
  const reuse = process.argv.includes("--no-build");
  log(reuse ? "using what target\\next holds" : "building Feresa Dev and the fake claude into target\\next");
  const built = reuse ? BUILT : buildDev(layout);
  if (!reuse) buildFakeClaude();
  installDev(layout, built);

  const app = await launch(layout, withFake);
  let page;
  ({ browser, page } = await attach(layout));
  const firstCore = coreFile(layout).pid;
  started.add(firstCore);
  if (coreFile(layout).helper) firstHelper = helperFile(layout).pid;
  log(`window ${app.pid}, core ${firstCore}`);

  // 1. The window alone, by itself.
  await page.evaluate(() => localStorage.setItem("feresa.e2e", "kept"));
  await openPages(page);
  const opened = await tabs(page);
  const windowOnly = stage(layout, { desktop: true, core: false, helper: true });
  await until("the window to see the staged build", 90_000, () => page.evaluate(async () => (await window.feresaShell.invoke("update_status")) !== null));
  await sleep(5_000);
  if (!running(app.pid)) throw new Error("the update went in while a page had text typed in it");
  await tab(page, "first").click();
  await inTheField(page, async (keyboard) => {
    await keyboard.press("Control+A");
    await keyboard.press("Delete");
  });
  await page.getByRole("tab").first().click();
  log("a window-only update waits for what is typed in a page");
  let offered = false;
  await until("the window-only update to put itself in", 120_000, async () => {
    const gone = !running(app.pid);
    if (!gone && (await answered(page.getByText("Update ready").count(), 0)) > 0) offered = true;
    return gone;
  });
  if (offered) throw new Error("a window-only update showed Update ready instead of putting itself in");
  leave(browser);
  ({ browser, page } = await attach(layout, PROJECT));
  const second = windowOf(layout);
  started.add(second.pid);
  await page.getByRole("status").getByText("Updated, nothing was stopped", { exact: true }).waitFor({ timeout: 10_000 });
  if ((await page.evaluate(() => localStorage.getItem("feresa.e2e"))) !== "kept") throw new Error("the page's storage did not survive");
  if (JSON.stringify(await tabs(page)) !== JSON.stringify(opened)) throw new Error(`the tabs were ${opened} and are ${await tabs(page)}`);
  if ((await page.locator("webview").count()) > 0) throw new Error("a page nobody looks at was loaded");
  await tab(page, "second").click();
  await until("the page in front", 15_000, async () => (await page.locator("webview").count()) === 1);
  await deleteSession(page);
  await until("its page to close", 15_000, async () => (await page.locator("webview").count()) === 0);
  if (coreFile(layout).pid !== firstCore || !running(firstCore)) throw new Error("the core did not survive a window-only update");
  if (existsSync(updateDir)) throw new Error("the update folder was not cleared");
  if (windowOnly.helper && stamp(join(install, HELPER)).sha256 !== windowOnly.helper.sha256) {
    throw new Error("the helper's file was not swapped with the window");
  }
  await until("the old programs to be deleted", 15_000, async () =>
    ["feresa.old.exe", "feresa-helper.old.exe"].every(leftoverGone),
  ).catch((error) => {
    throw new Error(`${error.message}: the install folder holds ${readdirSync(install).join(", ")}`);
  });
  log(
    `window-only update by itself: new window ${second.pid} took over, core ${firstCore} kept` +
      (windowOnly.helper ? ", helper file swapped" : ", no helper in this build"),
  );

  // 2. The window and the core.
  stage(layout, { desktop: true, core: true });
  await clickUpdate(page);
  // Beside a helper the core hands over without asking; without one the dialog asks first.
  const dialog = page.getByRole("dialog", { name: "Update and restart Feresa?" });
  let asked = false;
  await until("the dialog or the old window to exit", 30_000, async () => {
    asked = (await answered(dialog.count(), 0)) > 0;
    return asked || !running(second.pid);
  });
  if (asked !== (firstHelper === undefined)) {
    throw new Error(asked ? "the restart dialog opened beside a helper" : "a core update without a helper did not ask");
  }
  if (asked) {
    await dialog.getByText("Nothing is running now.", { exact: false }).waitFor();
    await dialog.getByRole("button", { name: "Update and restart" }).click();
  }
  await until("the old window to exit", 30_000, async () => !running(second.pid));
  await until("the old core to exit", 30_000, async () => !running(firstCore));
  const snapshots = existsSync(backupDir) ? readdirSync(backupDir).filter((f) => /^feresa-\d{8}-\d{6}Z\.db$/.test(f)) : [];
  if (snapshots.length === 0) throw new Error("the core update made no backup of the data");
  leave(browser);
  ({ browser, page } = await attach(layout, PROJECT));
  const third = windowOf(layout);
  started.add(third.pid);
  const secondCore = coreFile(layout).pid;
  started.add(secondCore);
  if (secondCore === firstCore) throw new Error("the core was not restarted");
  const core = processes(CORE).find((p) => p.pid === secondCore);
  if (core?.path.toLowerCase() !== join(install, CORE).toLowerCase()) throw new Error(`the new core runs from ${core?.path}`);
  await until("the old programs to be deleted", 15_000, async () =>
    readdirSync(install).every((f) => (!f.includes(".old.") && !f.endsWith(".failed")) || leftoverGone(f)),
  );
  log(`update with the core${asked ? " after the dialog" : ", handed over"}: new window ${third.pid}, new core ${secondCore}`);

  if (firstHelper !== undefined) {
    // 3. The window alone, staged before the start.
    const alone = await startWithStaged(third.pid, { desktop: true, core: false });
    const fourth = await nextWindow(alone.pid);
    const kept = coreFile(layout).pid;
    started.add(kept);
    log(`window-only update staged before the start: went in by itself, new window ${fourth}`);

    // 4. The core too, staged before the start.
    const both = await startWithStaged(fourth, { desktop: true, core: true });
    ({ browser, page } = await attach(layout, PROJECT));
    const [before, helper] = [coreFile(layout).pid, helperFile(layout).pid];
    started.add(before);
    started.add(helper);
    await page.getByRole("status").getByText("Update ready").waitFor({ timeout: 20_000 });
    if ((await page.getByText("Running chats restart and pick up again.").count()) > 0) {
      throw new Error("an update staged before the start was offered as a restart");
    }
    await clickUpdate(page);
    const fifth = await nextWindow(both.pid);
    started.add(coreFile(layout).pid);
    if (coreFile(layout).pid === before) throw new Error("the core was not replaced");
    if (helperFile(layout).pid !== helper) throw new Error("the helper did not live through the update");
    log(`core update staged before the start: handed over, new window ${fifth}`);
  }
  log("every update passed");
} catch (error) {
  failed = true;
  console.error(`[update-e2e] FAILED: ${error.message}`);
} finally {
  leave(browser);
  site.close();
  await cleanUp(layout);
  process.exit(failed ? 1 : 0);
}
