// Feresa as the owner has it installed, for the checks of an update that replaces its window: one build is installed, and
// others are staged for it.

import { appendFileSync, copyFileSync, cpSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { cleanUp, CORE, coreFile, DESKTOP, HELPER, helperFile, ps, scratchLayout, stamp, start, until } from "../e2e-lib.mjs";
import { App, electronPage, launcher, packed, release, target } from "./app.mjs";
import { placeWindow } from "./place.mjs";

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
    const [, app_version, protocol, schema, least, most] = ps(`& '${join(release, CORE)}' --version`).match(
      /^feresa-core (\S+) \(protocol (\d+), schema (\d+), helper-protocol (\d+)-(\d+)\)/,
    );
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
        const folder = join(target, `replaced-${process.pid}-${name}-${build}`);
        made.push(folder);
        rmSync(folder, { recursive: true, force: true });
        cpSync(packed, folder, { recursive: true });
        change(join(folder, "resources", "app"));
        placeWindow(folder, build, dataDir);
        mkdirSync(updateDir, { recursive: true });
        copyFileSync(launcher(build), join(updateDir, DESKTOP));
        for (const file of [CORE, HELPER]) copyFileSync(join(install, file), join(updateDir, file));
        const stamps = Object.fromEntries([["desktop", DESKTOP], ["core", CORE], ["helper", HELPER]].map(([part, file]) => [part, stamp(join(updateDir, file))]));
        const manifest = { app_version, protocol_version: Number(protocol), schema_version: Number(schema), built_ms: Date.now(), ...stamps, helper_protocol: [Number(least), Number(most)], window: build, leaves_pages: "--leaves-pages-1" };
        writeFileSync(join(updateDir, "manifest.json"), JSON.stringify(manifest));
      },
    });
  } catch (error) {
    await app.page?.screenshot({ path: join(target, `failed-${name}.png`), timeout: 5_000 }).catch(() => {});
    const log = join(layout.scratch, "window.log");
    throw new Error(`${error.stack}\n${existsSync(log) ? readFileSync(log, "utf8").slice(-2_000) : ""}`);
  } finally {
    await cleanUp(layout);
    for (const folder of made) rmSync(folder, { recursive: true, force: true });
  }
}

/** Makes it another program, which can only replace the one that runs. */
export const anotherProgram = (app) => appendFileSync(join(app, "main.cjs"), "\n// another program");

/** The web pages of the window at `port`, each over a line of its own: Playwright's would keep its look at them. */
export function pagesAt(port) {
  const targets = async () => (await (await fetch(`http://127.0.0.1:${port}/json`)).json()).filter(({ type }) => type === "webview");
  const send = async (part, method, params) => {
    const at = await until(`a page at ${part}`, 15_000, async () => (await targets()).find(({ url }) => url.includes(part)), 100);
    const line = new WebSocket(at.webSocketDebuggerUrl);
    await new Promise((resolve, reject) => Object.assign(line, { onopen: resolve, onerror: reject }));
    line.send(JSON.stringify({ id: 1, method, params }));
    const { result, error } = await new Promise((resolve) => (line.onmessage = ({ data }) => JSON.parse(data).id === 1 && resolve(JSON.parse(data))));
    line.close();
    if (error || result.exceptionDetails) throw new Error(`${method} in ${part}: ${JSON.stringify(error ?? result.exceptionDetails)}`);
    return result;
  };
  const run = async (part, expression) => (await send(part, "Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true })).result.value;
  const click = async (part, field) => {
    await until(`${field} in ${part}`, 15_000, () => run(part, `document.querySelector(${JSON.stringify(field)}) !== null`), 100);
    const { x, y } = await run(part, `(() => { const { x, y, width, height } = document.querySelector(${JSON.stringify(field)}).getBoundingClientRect(); return { x: x + width / 2, y: y + height / 2 }; })()`);
    for (const kind of ["mousePressed", "mouseReleased"]) await send(part, "Input.dispatchMouseEvent", { type: kind, x, y, button: "left", clickCount: 1 });
  };
  const type = async (part, field, text) => {
    await click(part, field);
    await send(part, "Input.insertText", { text });
  };
  return { addresses: async () => (await targets()).map(({ url }) => url), send, run, click, type };
}
