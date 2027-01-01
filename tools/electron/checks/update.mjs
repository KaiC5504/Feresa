// Updates: with a new core or of the window alone, and back when the new one does not start.

import { appendFileSync, copyFileSync, cpSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { cleanUp, clickUpdate, CORE, coreFile, DESKTOP, HELPER, helperFile, holdUpdate, leave, letUpdateIn, patient, processes, ps, running, scratchLayout, stamp, start, until } from "../../e2e-lib.mjs";
import { electronPage, fail, launcher, packed, release, target } from "../app.mjs";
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

export default async function update(says) {
  const layout = scratchLayout("feresa-electron-update-");
  const { install, dataDir, updateDir, started } = layout;
  const names = ["before", "first", "second", "broken", "third"];
  const builds = Object.fromEntries(names.map((name) => [name, { name, folder: name === "before" ? packed : join(target, `update-${name}`) }]));
  let browser;
  try {
    // Each has a program of its own: a window with the same one would only change its interface.
    for (const name of names.slice(1)) {
      const { folder } = builds[name];
      const main = join(folder, "resources", "app", "main.cjs");
      rmSync(folder, { recursive: true, force: true });
      cpSync(packed, folder, { recursive: true });
      if (name === "broken") writeFileSync(main, "process.exit(7);");
      else appendFileSync(main, `\n// ${name}`);
    }
    const exes = Object.fromEntries(names.map((name) => [name, launcher(name)]));
    mkdirSync(install, { recursive: true });
    copyFileSync(exes.before, join(install, DESKTOP));
    for (const name of [CORE, HELPER]) copyFileSync(join(release, name), join(install, name));
    placeWindow(builds.before.folder, "before", dataDir);

    const env = { FERESA_CLAUDE_EXE: join(release, "feresa-fake-claude.exe"), FERESA_LINK_LOOPBACK: "1", FERESA_PHONE_NET: "off", FERESA_TAKE_PLACE: "1" };
    let since = Date.now();
    start(layout, env);
    let page;
    ({ browser, page } = await electronPage(layout, since));
    // Held before it is staged: a build that is there at the start can go in before the check has the page.
    await holdUpdate(page);
    stage(layout, builds.first, exes.first, true);
    await page.getByText("Add a project to start").first().waitFor({ timeout: patient(30_000) });
    const before = windowOf(layout, "before") ?? fail("the installed window does not run from its folder");
    started.add(before.pid);
    started.add(coreFile(layout).pid);
    started.add(helperFile(layout).pid);
    const helper = helperFile(layout).pid;
    await page.evaluate(() => localStorage.setItem("feresa.check", "kept"));

    since = await letUpdateIn(page);
    await until("the installed window to go", 60_000, async () => !running(before.pid));
    leave(browser);
    ({ browser, page } = await electronPage(layout, since));
    await page.getByText("Add a project to start").first().waitFor({ timeout: patient(30_000) });
    const first = windowOf(layout, "first") ?? fail("the new window does not run from its folder");
    started.add(first.pid);
    started.add(coreFile(layout).pid);
    const isUsable = async ({ pid }) => {
      const seen = await look(page, pid);
      if (!seen.visible || !seen.drawn || !seen.heard) fail(`the window that took over is ${JSON.stringify(seen)}`);
    };
    await isUsable(first);
    if ((await page.evaluate(() => localStorage.getItem("feresa.check"))) !== "kept") fail("the window that took over lost the settings");
    if (helperFile(layout).pid !== helper || !running(helper)) fail("the helper, with every agent, did not live through it");
    const isGone = (program) => readdirSync(install).every((file) => !file.startsWith(`${program}.old`));
    await until("the old window's program to go", 20_000, async () => isGone("feresa"));
    says("an update with a new core puts in a window that is drawn, hears the mouse and has the settings, and the helper with the agents stays");

    const core = coreFile(layout).pid;
    leave(browser);
    since = Date.now();
    stage(layout, builds.second, exes.second, false);
    await until("the next window to take over by itself", 100_000, async () => !running(first.pid));
    ({ browser, page } = await electronPage(layout, since));
    await page.getByRole("status").getByText("Updated, nothing was stopped", { exact: true }).waitFor({ timeout: patient(15_000) });
    const second = windowOf(layout, "second") ?? fail("the second window does not run from its folder");
    started.add(second.pid);
    await isUsable(second);
    if ((await page.evaluate(() => localStorage.getItem("feresa.check"))) !== "kept") fail("the second window lost the settings");
    if (coreFile(layout).pid !== core || !running(core)) fail("the core did not live through a window's update");
    await until("the first window's files to go", 20_000, async () => !existsSync(join(dataDir, "window", "first")));
    // It stays for 3 minutes, in case the new one fails, and Feresa looks once a minute.
    await until("the old core to go", 270_000, async () => isGone("feresa-core"));
    says("a window alone updates by itself, with the settings, and the core goes on");

    leave(browser);
    since = Date.now();
    stage(layout, builds.broken, exes.broken, false);
    await until("the broken window's turn", 100_000, async () => !running(second.pid));
    ({ browser, page } = await electronPage(layout, since));
    await page.getByText("Add a project to start").first().waitFor({ timeout: patient(30_000) });
    const back = windowOf(layout, "second") ?? fail("the window from before is not back");
    started.add(back.pid);
    if (stamp(join(install, DESKTOP)).sha256 !== stamp(exes.second).sha256) fail("the program from before is not back in place");
    if (existsSync(updateDir)) fail("the broken build is offered again");
    if ((await page.evaluate(() => localStorage.getItem("feresa.handover"))) === null) fail("the window from before took the note of the update");
    if ((await page.getByText(/^(Updated, nothing was stopped|Feresa updated\.)$/).count()) > 0) fail("the window from before says that it updated");
    says("a window that does not start gives its place back to the one before, which says nothing of an update");

    leave(browser);
    since = Date.now();
    // It ends at once, as it is given no folder of a helper's.
    stage(layout, builds.third, exes.third, true, join(release, "feresa-fake-claude.exe"));
    ({ browser, page } = await electronPage(layout, back.created - 1));
    since = await clickUpdate(page);
    await until("the window with a core that does not start", 60_000, async () => !running(back.pid));
    leave(browser);
    ({ browser, page } = await electronPage(layout, since));
    await page.getByText("Feresa went back to the version before", { exact: false }).waitFor({ timeout: patient(30_000) });
    await page.getByText("Add a project to start").first().waitFor({ timeout: patient(30_000) });
    says("a core that does not start gives its place back to the one before, and the window reaches it");
  } catch (error) {
    const log = join(layout.scratch, "window.log");
    throw new Error(`${error.stack}\n${existsSync(log) ? readFileSync(log, "utf8").slice(-2000) : ""}`);
  } finally {
    leave(browser);
    await cleanUp(layout);
  }
}
