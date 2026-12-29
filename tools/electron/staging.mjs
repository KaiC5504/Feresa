// Builds that a window which runs can take in, staged for it as `tools/update.ps1` does.

import { appendFileSync, copyFileSync, cpSync, mkdirSync, readdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { CORE, DESKTOP, HELPER, ps, stamp } from "../e2e-lib.mjs";
import { packed, release, target } from "./app.mjs";
import { placeWindow } from "./place.mjs";

const folderOf = (name) => join(target, `build-${process.pid}-${name}`);

export const forget = (names) => names.forEach((name) => rmSync(folderOf(name), { recursive: true, force: true }));

/** The packed window under another name, for `change` to change in its `resources/app`. */
export function copyOf(name, change) {
  const folder = folderOf(name);
  rmSync(folder, { recursive: true, force: true });
  cpSync(packed, folder, { recursive: true });
  change(join(folder, "resources", "app"));
  return { name, folder };
}

/** One with an interface of its own: `line` runs in it first. With `newStyles` its stylesheet is another file. */
export const withInterface = (name, line, newStyles = false) =>
  copyOf(name, (app) => {
    const page = join(app, "page");
    const html = readFileSync(join(page, "index.html"), "utf8");
    const [, script] = html.match(/<script type="module"[^>]* src="\/assets\/([^"]+)"/);
    // As in a real build, whatever uses the changed script has a new name too: a module is loaded once for each address.
    const scripts = readdirSync(join(page, "assets")).filter((file) => file.endsWith(".js"));
    const own = new Map(scripts.map((file) => [file, file.replace(/\.js$/, `-${name}.js`)]));
    // Scripts name the stylesheet as well, and load it when it is not in the page under that name.
    if (newStyles) own.set(html.match(/<link rel="stylesheet"[^>]* href="\/assets\/([^"]+)"/)[1], `styles-${name}.css`);
    for (const file of [join(page, "index.html"), ...scripts.map((one) => join(page, "assets", one))])
      writeFileSync(file, readFileSync(file, "utf8").replace(/[\w.-]+\.(?:js|css)\b/g, (found) => own.get(found) ?? found));
    for (const [from, to] of own) renameSync(join(page, "assets", from), join(page, "assets", to));
    const main = join(page, "assets", own.get(script));
    writeFileSync(main, `${line}\n${readFileSync(main, "utf8")}`);
  });

/** Leaves the program's name and its starter where a check can read them. */
const says = (name) => `{ const own = exports.start; exports.start = (starter, kept) => {
  const running = own(starter, kept); globalThis.programIs = ${JSON.stringify(name)}; globalThis.programStarter = starter; return running; }; }`;

/** Writes the window's program, another than the packed one, into `code`, and its native module, which is another too unless `sharesModule`. */
export function writeProgram(code, name, line = "", sharesModule = false) {
  mkdirSync(code, { recursive: true });
  const own = join(packed, "resources", "app", "code");
  writeFileSync(join(code, "code.cjs"), `${readFileSync(join(own, "code.cjs"), "utf8")}\n${says(name)}\n${line}\n`);
  copyFileSync(join(own, "feresa-shell.node"), join(code, "feresa-shell.node"));
  if (!sharesModule) appendFileSync(join(code, "feresa-shell.node"), name);
}

/** One with a program of its own, at the end of which `line` runs. */
export const withProgram = (name, line, sharesModule) => copyOf(name, (app) => writeProgram(join(app, "code"), name, line, sharesModule));

/** Writes the manifest of the programs in `updateDir`, with `more` in it. The core is asked its version once, before anything is staged. */
export function manifestIn(updateDir) {
  const [, app_version, protocol, schema, least, most] = ps(`& '${join(release, CORE)}' --version`).match(
    /^feresa-core (\S+) \(protocol (\d+), schema (\d+), helper-protocol (\d+)-(\d+)\)/,
  );
  return (more) => {
    const [desktop, core, helper] = [DESKTOP, CORE, HELPER].map((file) => stamp(join(updateDir, file)));
    const versions = { app_version, protocol_version: Number(protocol), schema_version: Number(schema), helper_protocol: [Number(least), Number(most)] };
    writeFileSync(join(updateDir, "manifest.json"), JSON.stringify({ ...versions, built_ms: Date.now(), desktop, core, helper, ...more }));
  };
}

/** Installs the packed window for `app`, which is still to start. Gives what stages a build for it. */
export function installFor(app) {
  const { dataDir } = app.layout;
  const [install, updateDir] = [join(app.root, "install"), join(dataDir, "update")];
  mkdirSync(install, { recursive: true });
  for (const name of [CORE, HELPER]) copyFileSync(join(release, name), join(install, name));
  writeFileSync(join(install, DESKTOP), "before");
  app.folder = placeWindow(packed, "before", dataDir);
  app.flags = [`--install-dir=${install}`];
  const writeManifest = manifestIn(updateDir);
  const stage = ({ name, folder }, newCore = false, brokenCore = false) => {
    placeWindow(folder, name, dataDir);
    mkdirSync(updateDir, { recursive: true });
    writeFileSync(join(updateDir, DESKTOP), name);
    for (const file of [CORE, HELPER]) copyFileSync(join(install, file), join(updateDir, file));
    // It ends at once, as it is given no folder of a helper's.
    if (brokenCore) copyFileSync(join(release, "feresa-fake-claude.exe"), join(updateDir, CORE));
    if (newCore) appendFileSync(join(updateDir, CORE), "another");
    writeManifest({ window: name });
  };
  return { install, stage };
}
