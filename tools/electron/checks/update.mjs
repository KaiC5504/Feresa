// Updates: from the Tauri window to this one with what it kept, from this one to the next by itself,
// and back when the new one does not start.

import { appendFileSync, copyFileSync, cpSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { chromium, cleanUp, clickUpdate, CORE, coreFile, DESKTOP, freePort, HELPER, helperFile, leave, processes, ps, running, scratchLayout, stamp, start, until } from "../../e2e-lib.mjs";
import { fail, launcher, packed, release, target } from "../app.mjs";
import { look } from "../look.mjs";
import { placeWindow } from "../place.mjs";

const version = (core) => {
  const line = ps(`& '${core}' --version`);
  return line.match(/^feresa-core (\S+) \(protocol (\d+), schema (\d+), helper-protocol (\d+)-(\d+)\)/).slice(1);
};

/** Offers the installed programs again, with another window and, when asked, another core, or one that does not start. */
function stage({ install, dataDir, updateDir }, window, exe, newCore, brokenCore) {
  placeWindow(window.folder, window.name, dataDir);
  mkdirSync(updateDir, { recursive: true });
  copyFileSync(exe, join(updateDir, DESKTOP));
  for (const name of [CORE, HELPER]) copyFileSync(join(install, name), join(updateDir, name));
  if (brokenCore) copyFileSync(brokenCore, join(updateDir, CORE));
  if (newCore) appendFileSync(join(updateDir, CORE), "another");
  const [app_version, protocol, schema, least, most] = version(join(install, CORE));
  const manifest = {
    app_version,
    protocol_version: Number(protocol),
    schema_version: Number(schema),
    built_ms: Date.now(),
    desktop: stamp(join(updateDir, DESKTOP)),
    core: stamp(join(updateDir, CORE)),
    helper: stamp(join(updateDir, HELPER)),
    helper_protocol: [Number(least), Number(most)],
    window: window.name,
  };
  writeFileSync(join(updateDir, "manifest.json"), JSON.stringify(manifest));
}

/** Every process of a window has its path; the window's own is there first. */
const windowOf = ({ dataDir }, name) =>
  processes(DESKTOP)
    .filter(({ path }) => path.toLowerCase() === join(dataDir, "window", name, DESKTOP).toLowerCase())
    .sort((one, other) => one.created - other.created)[0];

/** The page of a window that began after `since`. Chromium writes the port it took into its folder. */
async function electronPage({ dataDir }, since) {
  const file = join(dataDir, "electron", "DevToolsActivePort");
  const browser = await until("the new window's port", 60_000, () => {
    if (statSync(file).mtimeMs < since) return undefined;
    return chromium.connectOverCDP(`http://127.0.0.1:${readFileSync(file, "utf8").split("\n")[0]}`);
  });
  const page = await until("the new window's page", 30_000, async () =>
    browser.contexts().flatMap((context) => context.pages()).find((one) => one.url() === "feresa://app/"),
  );
  return { browser, page };
}

const draftImage = { media_type: "image/png", data_base64: "aGk=", name: "kite.png" };

export default async function update(says) {
  const layout = scratchLayout("feresa-electron-update-");
  const { install, dataDir, updateDir, started } = layout;
  const builds = ["first", "second", "broken"].map((name) => ({ name, folder: name === "broken" ? join(target, "broken") : packed }));
  let browser;
  try {
    rmSync(join(target, "broken"), { recursive: true, force: true });
    cpSync(packed, join(target, "broken"), { recursive: true });
    writeFileSync(join(target, "broken", "resources", "app", "main.cjs"), "process.exit(7);");
    const exes = builds.map(({ name }) => launcher(name));
    mkdirSync(install, { recursive: true });
    for (const name of [DESKTOP, CORE, HELPER]) copyFileSync(join(release, name), join(install, name));

    const port = await freePort();
    const env = { WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}`, FERESA_CLAUDE_EXE: join(release, "feresa-fake-claude.exe"), FERESA_LINK_LOOPBACK: "1", FERESA_PHONE_NET: "off", FERESA_TAKE_PLACE: "1" };
    // A build staged before the start is judged as soon as the page has its core, not at the next minute.
    stage(layout, builds[0], exes[0], true);
    const before = start(layout, env);
    let page;
    browser = await until("today's window", 60_000, () => chromium.connectOverCDP(`http://127.0.0.1:${port}`));
    page = await until("its page", 30_000, async () =>
      browser.contexts().flatMap((context) => context.pages()).find((one) => one.url().startsWith("http://tauri.localhost")),
    );
    await page.getByText("Add a project to start").first().waitFor({ timeout: 30_000 });
    started.add(coreFile(layout).pid);
    started.add(helperFile(layout).pid);
    const helper = helperFile(layout).pid;
    await page.evaluate(async (image) => {
      localStorage.setItem("feresa.check", "kept");
      const db = await new Promise((resolve) => {
        const request = indexedDB.open("feresa-drafts", 2);
        request.onupgradeneeded = () => ["images", "files"].forEach((name) => request.result.createObjectStore(name));
        request.onsuccess = () => resolve(request.result);
      });
      await new Promise((resolve) => {
        const work = db.transaction("images", "readwrite");
        work.objectStore("images").put([image], "draft-check");
        work.oncomplete = resolve;
      });
      db.close();
    }, draftImage);

    let since = await clickUpdate(page);
    await until("today's window to go", 60_000, async () => !running(before.pid));
    leave(browser);
    ({ browser, page } = await electronPage(layout, since));
    await page.getByText("Add a project to start").first().waitFor({ timeout: 30_000 });
    const first = windowOf(layout, "first") ?? fail("the new window does not run from its folder");
    started.add(first.pid);
    started.add(coreFile(layout).pid);
    const isUsable = async ({ pid }) => {
      const seen = await look(page, pid);
      if (!seen.visible || !seen.drawn || !seen.heard) fail(`the window that took over is ${JSON.stringify(seen)}`);
    };
    await isUsable(first);
    const kept = await page.evaluate(async () => {
      const db = await new Promise((resolve) => {
        const request = indexedDB.open("feresa-drafts", 2);
        request.onsuccess = () => resolve(request.result);
      });
      const images = await new Promise((resolve) => {
        const request = db.transaction("images").objectStore("images").get("draft-check");
        request.onsuccess = () => resolve(request.result);
      });
      db.close();
      return { setting: localStorage.getItem("feresa.check"), images };
    });
    if (kept.setting !== "kept" || kept.images?.[0]?.data_base64 !== draftImage.data_base64) fail(`it did not keep the drafts: ${JSON.stringify(kept)}`);
    if (helperFile(layout).pid !== helper || !running(helper)) fail("the helper, with every agent, did not live through it");
    await until("the old programs to go", 20_000, async () => readdirSync(install).every((file) => !/^feresa(-core)?\.old/.test(file)));
    says("today's window updates to this one, which is drawn, hears the mouse and has its settings and drafts, and the helper with the agents stays");

    const core = coreFile(layout).pid;
    leave(browser);
    since = Date.now();
    stage(layout, builds[1], exes[1], false);
    await until("the next window to take over by itself", 100_000, async () => !running(first.pid));
    ({ browser, page } = await electronPage(layout, since));
    await page.getByRole("status").getByText("Updated, nothing was stopped", { exact: true }).waitFor({ timeout: 15_000 });
    const second = windowOf(layout, "second") ?? fail("the second window does not run from its folder");
    started.add(second.pid);
    await isUsable(second);
    if ((await page.evaluate(() => localStorage.getItem("feresa.check"))) !== "kept") fail("the second window lost the settings");
    if (coreFile(layout).pid !== core || !running(core)) fail("the core did not live through a window's update");
    await until("the first window's files to go", 20_000, async () => !existsSync(join(dataDir, "window", "first")));
    says("a window alone updates by itself, with the settings, and the core goes on");

    leave(browser);
    since = Date.now();
    stage(layout, builds[2], exes[2], false);
    await until("the broken window's turn", 100_000, async () => !running(second.pid));
    ({ browser, page } = await electronPage(layout, since));
    await page.getByText("Add a project to start").first().waitFor({ timeout: 30_000 });
    const back = windowOf(layout, "second") ?? fail("the window from before is not back");
    started.add(back.pid);
    if (stamp(join(install, DESKTOP)).sha256 !== stamp(exes[1]).sha256) fail("the program from before is not back in place");
    if (existsSync(updateDir)) fail("the broken build is offered again");
    says("a window that does not start gives its place back to the one before");

    leave(browser);
    since = Date.now();
    // It ends at once, as it is given no folder of a helper's.
    stage(layout, builds[1], exes[1], true, join(release, "feresa-fake-claude.exe"));
    ({ browser, page } = await electronPage(layout, back.created - 1));
    since = await clickUpdate(page);
    await until("the window with a core that does not start", 60_000, async () => !running(back.pid));
    leave(browser);
    ({ browser, page } = await electronPage(layout, since));
    await page.getByText("Feresa went back to the version before", { exact: false }).waitFor({ timeout: 30_000 });
    await page.getByText("Add a project to start").first().waitFor({ timeout: 30_000 });
    says("a core that does not start gives its place back to the one before, and the window reaches it");
  } catch (error) {
    const log = join(layout.scratch, "window.log");
    throw new Error(`${error.message}\n${existsSync(log) ? readFileSync(log, "utf8").slice(-2000) : ""}`);
  } finally {
    leave(browser);
    await cleanUp(layout);
  }
}
