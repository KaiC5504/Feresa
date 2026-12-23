// Puts Feresa's window together: Electron, the interface, the main program and the native module, as
// one folder to run from.
//
//   node tools/electron/pack.mjs <native module> <folder> [--dev]    prints the build's name

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, cpSync, readdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join, relative, sep } from "node:path";
import { pathToFileURL } from "node:url";
import { repo } from "../e2e-lib.mjs";

const desktop = join(repo, "apps", "desktop");
const own = createRequire(join(desktop, "package.json"));
const load = (name) => import(pathToFileURL(own.resolve(name)).href);

/** Windows shows these for the program: in the taskbar, in Task Manager and on a pin. */
async function name(exe, product, version) {
  const { NtExecutable, NtExecutableResource, Resource, Data } = await load("resedit");
  const program = NtExecutable.from(readFileSync(exe), { ignoreCert: true });
  const resources = NtExecutableResource.from(program);
  const icon = Data.IconFile.from(readFileSync(join(desktop, "src-tauri", "icons", "icon.ico")));
  const [{ id, lang }] = Resource.IconGroupEntry.fromEntries(resources.entries);
  Resource.IconGroupEntry.replaceIconsForResource(
    resources.entries,
    id,
    lang,
    icon.icons.map(({ data }) => data),
  );
  const [about] = Resource.VersionInfo.fromEntries(resources.entries);
  const [language] = about.getAllLanguagesForStringValues();
  about.setFileVersion(version);
  about.setProductVersion(version);
  about.setStringValues(language, {
    ProductName: product,
    FileDescription: product,
    InternalName: product,
    OriginalFilename: "feresa.exe",
    CompanyName: "",
    LegalCopyright: "",
  });
  about.outputToResourceEntries(resources.entries);
  resources.outputResource(program);
  writeFileSync(exe, Buffer.from(program.generate()));
}

/** What a program could do with Electron besides being Feresa, off. */
async function harden(exe) {
  const { flipFuses, FuseV1Options: Fuse, FuseVersion } = await load("@electron/fuses");
  await flipFuses(exe, {
    version: FuseVersion.V1,
    [Fuse.RunAsNode]: false,
    [Fuse.EnableNodeOptionsEnvironmentVariable]: false,
    [Fuse.EnableNodeCliInspectArguments]: false,
    [Fuse.EnableCookieEncryption]: true,
    [Fuse.GrantFileProtocolExtraPrivileges]: false,
  });
}

function nameOf(folder) {
  const all = createHash("sha256");
  const files = readdirSync(folder, { recursive: true, withFileTypes: true }).filter((entry) => entry.isFile());
  for (const path of files.map((entry) => join(entry.parentPath, entry.name)).sort()) {
    all.update(relative(folder, path).split(sep).join("/"));
    all.update(createHash("sha256").update(readFileSync(path)).digest());
  }
  return all.digest("hex").slice(0, 16);
}

/** Gives the name of the build, which changes with anything in it. */
export async function packWindow(native, folder, dev) {
  // Vite and Electron's own files say things of their own; only the name may reach the caller's output.
  for (const line of ["npx vite build", "npx vite build -c vite.electron.config.ts"])
    if (spawnSync(line, { cwd: desktop, shell: true, stdio: ["ignore", 2, 2] }).status !== 0) throw new Error(`${line} failed`);
  rmSync(folder, { recursive: true, force: true });
  cpSync(join(desktop, "node_modules", "electron", "dist"), folder, { recursive: true });
  const exe = join(folder, "feresa.exe");
  renameSync(join(folder, "electron.exe"), exe);
  rmSync(join(folder, "resources", "default_app.asar"), { force: true });
  for (const file of readdirSync(join(folder, "locales"))) if (file !== "en-US.pak") rmSync(join(folder, "locales", file));
  const { version } = JSON.parse(readFileSync(join(desktop, "package.json"), "utf8"));
  await name(exe, dev ? "Feresa Dev" : "Feresa", version);
  await harden(exe);
  const app = join(folder, "resources", "app");
  cpSync(join(desktop, "dist-electron"), app, { recursive: true });
  cpSync(join(desktop, "dist"), join(app, "page"), { recursive: true });
  copyFileSync(native, join(app, "feresa-shell.node"));
  writeFileSync(join(app, "package.json"), JSON.stringify({ name: "feresa", version, main: "main.cjs" }));
  return nameOf(folder);
}

if (process.argv[1] === import.meta.filename) {
  const [native, folder, dev] = process.argv.slice(2);
  if (folder === undefined) throw new Error("say where the native module is and where the window goes");
  console.log(await packWindow(native, folder, dev === "--dev"));
}
