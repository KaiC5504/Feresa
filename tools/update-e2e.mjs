// End-to-end check of both in-app update kinds on Feresa Dev, in scratch folders.
//
//   node tools/update-e2e.mjs
//
// Builds the debug app into target\next (tools/update.ps1 -Dev), installs it into a scratch
// folder, starts it with a scratch data folder and FERESA_NO_FOCUS=1, then:
//   1. stages a build whose window differs, and whose helper program too when the build has one,
//      and, without a click (the window is out of focus), checks it put itself in: the new
//      window started while the old one still ran, kept the page's storage and said "Updated,
//      nothing was stopped", the core kept running and the helper's file was swapped;
//   2. stages a build whose core differs too, clicks Update, confirms "Update and restart", and
//      checks the data was backed up, both were replaced and the new window reached the new core;
//   3. quits, stages a build whose window differs and starts Feresa: it puts itself in, unasked;
//   4. quits, stages a build whose core differs too and starts Feresa: it is offered as one that
//      stops nothing, and hands over once Update is clicked.
// It only ever stops processes it started, by pid. It refuses to run beside another Feresa Dev,
// which the new window would hand itself over to.

import { existsSync, readdirSync } from "node:fs";
import { join } from "node:path";
import {
  attach,
  buildDev,
  cleanUp,
  clickUpdate,
  CORE,
  Core,
  coreFile,
  DESKTOP,
  freePort,
  HELPER,
  helperFile,
  installDev,
  launch,
  processes,
  refuseBesideFeresaDev,
  running,
  runsFromInstall,
  scratchLayout,
  stage,
  stamp,
  until,
} from "./e2e-lib.mjs";

const layout = scratchLayout("feresa-update-e2e-");
const { install, backupDir, updateDir, started } = layout;

const log = (line) => console.log(`[update-e2e] ${line}`);

/** The helper before the update, which keeps running from its renamed file. */
let firstHelper;

/** A helper an update left running from its old file keeps that file until it exits. */
const leftoverGone = (file) =>
  !existsSync(join(install, file)) || (file === "feresa-helper.old.exe" && firstHelper !== undefined && running(firstHelper));

const desktopsFromInstall = () => runsFromInstall(layout, DESKTOP);

let browser;

/** Quits this run's Feresa, stages a build and starts Feresa again with it waiting. */
async function startWithStaged(window, change) {
  const pids = [window, coreFile(layout).pid, helperFile(layout).pid];
  const core = await Core.open(layout);
  await browser.close().catch(() => {});
  process.kill(window);
  await core.request("core.shutdown", {});
  await until("Feresa to quit", 30_000, async () => pids.every((pid) => !running(pid)));
  stage(layout, change);
  const port = await freePort();
  const app = launch(layout, port);
  return { app, port };
}

/** The window that took over, with its page, once `old` has gone. */
async function nextWindow(old, port) {
  await until("the old window to exit", 30_000, async () => !running(old));
  await browser?.close().catch(() => {});
  const attached = await attach(port);
  browser = attached.browser;
  const [next] = desktopsFromInstall();
  if (next === undefined) throw new Error("no new window runs from the install folder");
  started.add(next.pid);
  await attached.page.getByRole("status").getByText("Updated, nothing was stopped", { exact: true }).waitFor({ timeout: 10_000 });
  return next.pid;
}

let failed = false;
try {
  refuseBesideFeresaDev();
  log("building Feresa Dev into target\\next");
  installDev(layout, buildDev(layout));

  const port = await freePort();
  const app = launch(layout, port);
  let firstExited;
  app.on("exit", () => (firstExited = Date.now()));
  ({ browser } = await attach(port));
  const firstCore = coreFile(layout).pid;
  started.add(firstCore);
  if (coreFile(layout).helper) firstHelper = helperFile(layout).pid;
  log(`window ${app.pid}, core ${firstCore}`);

  // 1. The window alone, by itself.
  let page = browser.contexts().flatMap((c) => c.pages()).find((p) => p.url().startsWith("http://tauri.localhost"));
  await page.evaluate(() => localStorage.setItem("feresa.e2e", "kept"));
  const windowOnly = stage(layout, { desktop: true, core: false, helper: true });
  let offered = false;
  await until("the window-only update to put itself in", 120_000, async () => {
    if ((await page.getByText("Update ready").count().catch(() => 0)) > 0 && firstExited === undefined) offered = true;
    return firstExited !== undefined;
  });
  if (offered) throw new Error("a window-only update showed Update ready instead of putting itself in");
  await browser.close().catch(() => {});
  ({ browser, page } = await attach(port));
  const [second] = desktopsFromInstall();
  if (second === undefined) throw new Error("no new window runs from the install folder");
  started.add(second.pid);
  // Sampling both windows at once misses a short overlap, so the times are compared instead.
  if (!(second.created < firstExited)) throw new Error("the new window did not start before the old one exited");
  await page.getByRole("status").getByText("Updated, nothing was stopped", { exact: true }).waitFor({ timeout: 10_000 });
  if ((await page.evaluate(() => localStorage.getItem("feresa.e2e"))) !== "kept") throw new Error("the page's storage did not survive");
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
    asked = (await dialog.count().catch(() => 0)) > 0;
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
  await browser.close().catch(() => {});
  ({ browser, page } = await attach(port));
  const [third] = desktopsFromInstall();
  if (third === undefined) throw new Error("no new window runs from the install folder");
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
    const fourth = await nextWindow(alone.app.pid, alone.port);
    const kept = coreFile(layout).pid;
    started.add(kept);
    log(`window-only update staged before the start: went in by itself, new window ${fourth}`);

    // 4. The core too, staged before the start.
    const both = await startWithStaged(fourth, { desktop: true, core: true });
    ({ browser, page } = await attach(both.port));
    const [before, helper] = [coreFile(layout).pid, helperFile(layout).pid];
    started.add(before);
    started.add(helper);
    await page.getByRole("status").getByText("Update ready").waitFor({ timeout: 20_000 });
    if ((await page.getByText("Running chats restart and pick up again.").count()) > 0) {
      throw new Error("an update staged before the start was offered as a restart");
    }
    await clickUpdate(page);
    const fifth = await nextWindow(both.app.pid, both.port);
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
  await browser?.close().catch(() => {});
  await cleanUp(layout);
  process.exit(failed ? 1 : 0);
}
