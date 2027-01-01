// Feresa as the owner has it installed, for the checks of an update that replaces its window: one build is installed, and
// others are staged for it.

import { appendFileSync, copyFileSync, existsSync, mkdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { cleanUp, CORE, coreFile, DESKTOP, HELPER, helperFile, scratchLayout, start, until } from "../e2e-lib.mjs";
import { App, electronPage, launcher, packed, release, target } from "./app.mjs";
import { inspect } from "./inspector.mjs";
import { placeWindow } from "./place.mjs";
import { copyOf, forget, manifestIn } from "./staging.mjs";

/** Runs `work` with an installed Feresa, which is gone afterwards. */
export async function withInstalled(name, work, env = {}) {
  const layout = scratchLayout(`feresa-electron-${name}-`);
  const { install, dataDir, updateDir, started } = layout;
  const made = [];
  const app = Object.assign(new App(layout.scratch), { layout });
  try {
    mkdirSync(install, { recursive: true });
    copyFileSync(launcher("before"), join(install, DESKTOP));
    for (const file of [CORE, HELPER]) copyFileSync(join(release, file), join(install, file));
    placeWindow(packed, "before", dataDir);
    const writeManifest = manifestIn(updateDir);
    return await work({
      layout,
      app,
      async begin() {
        start(layout, { FERESA_CLAUDE_EXE: join(release, "feresa-fake-claude.exe"), FERESA_LINK_LOOPBACK: "1", FERESA_PHONE_NET: "off", FERESA_TAKE_PLACE: "1", ...env });
        const running = await electronPage(layout, 0);
        app.page = running.page;
        await app.addProject();
        for (const { pid } of [helperFile(layout), coreFile(layout)]) started.add(pid);
        return running;
      },
      /** Stages a build whose window is the packed one with what `change` does to its folder. */
      stage(build, change) {
        const own = `${name}-${build}`;
        made.push(own);
        placeWindow(copyOf(own, change).folder, build, dataDir);
        mkdirSync(updateDir, { recursive: true });
        copyFileSync(launcher(build), join(updateDir, DESKTOP));
        for (const file of [CORE, HELPER]) copyFileSync(join(install, file), join(updateDir, file));
        writeManifest({ window: build, leaves_pages: "--leaves-pages-1" });
      },
    });
  } catch (error) {
    await app.page?.screenshot({ path: join(target, `failed-${name}.png`), timeout: 5_000 }).catch(() => {});
    const log = join(layout.scratch, "window.log");
    throw new Error(`${error.stack}\n${existsSync(log) ? readFileSync(log, "utf8").slice(-2_000) : ""}`);
  } finally {
    await cleanUp(layout);
    forget(made);
  }
}

/** Makes it another program, which can only replace the one that runs. */
export const anotherProgram = (app) => appendFileSync(join(app, "main.cjs"), "\n// another program");

/** The web pages of the window at `port`, each over a line of its own: Playwright's would keep its look at them. */
export function pagesAt(port) {
  const targets = async () => (await (await fetch(`http://127.0.0.1:${port}/json`)).json()).filter(({ type }) => type === "webview");
  const send = async (part, method, params) => {
    const at = await until(`a page at ${part}`, 15_000, async () => (await targets()).find(({ url }) => url.includes(part)), 100);
    const line = await inspect(at);
    const failed = ({ message }) => Promise.reject(new Error(`${method} in ${part}: ${message}`));
    return line.send(method, params).catch(failed).finally(line.close);
  };
  const run = async (part, expression) => (await send(part, "Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true })).result.value;
  const click = async (part, field) => {
    await until(`${field} in ${part}`, 15_000, () => run(part, `document.querySelector(${JSON.stringify(field)}) !== null`), 100);
    const { x, y } = await run(part, `(() => { const { x, y, width, height } = document.querySelector(${JSON.stringify(field)}).getBoundingClientRect(); return { x: x + width / 2, y: y + height / 2 }; })()`);
    for (const kind of ["mousePressed", "mouseReleased"]) await send(part, "Input.dispatchMouseEvent", { type: kind, x, y, button: "left", clickCount: 1 });
  };
  const type = async (part, field, text) => {
    // Chromium drops every press until the page has painted.
    await until(`the focus in ${field}`, 15_000, async () => {
      await click(part, field);
      return run(part, `document.activeElement === document.querySelector(${JSON.stringify(field)})`);
    }, 100);
    await send(part, "Input.insertText", { text });
  };
  return { addresses: async () => (await targets()).map(({ url }) => url), send, run, click, type };
}
