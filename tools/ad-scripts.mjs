// Packs uBlock Origin's own small scripts, which its lists only name, from one fixed release: node tools/ad-scripts.mjs
//
// Read what changed in `src/js/resources` of uBlock before raising the release. The ones for trusted
// lists stay out: with them a list could bring code of its own into a page. uBlock marks them, or only names them so.

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { gzipSync } from "node:zlib";

const RELEASE = "1.78.2";
const SHA256 = "90addb42dd682327aabea39492b49fdc91cd3294a7af1bec05268ba4e052218d";

const answer = await fetch(`https://github.com/gorhill/uBlock/archive/refs/tags/${RELEASE}.tar.gz`);
if (!answer.ok) throw new Error(`GitHub answered ${answer.status}`);
const packed = Buffer.from(await answer.arrayBuffer());
const sum = createHash("sha256").update(packed).digest("hex");
if (sum !== SHA256) throw new Error(`the release is not the one that was read: ${sum}`);

const folder = mkdtempSync(join(tmpdir(), "feresa-ublock-"));
try {
  mkdirSync(join(folder, "from"));
  writeFileSync(join(folder, "release.tar.gz"), packed);
  const { status } = spawnSync("tar", ["-xzf", "../release.tar.gz", "--strip-components=1"], { cwd: join(folder, "from"), stdio: "inherit" });
  if (status !== 0) throw new Error("the release could not be unpacked");
  writeFileSync(join(folder, "from", "package.json"), '{ "type": "module" }');
  const { builtinScriptlets } = await import(pathToFileURL(join(folder, "from", "src", "js", "resources", "scriptlets.js")).href);

  const byName = new Map(builtinScriptlets.map((one) => [one.name, one]));
  const isTrusted = ({ name, aliases = [], requiresTrust }) => requiresTrust || [name, ...aliases].some((one) => one.startsWith("trusted-"));
  const wanted = new Set();
  const want = (name) => {
    const one = byName.get(name);
    if (one === undefined) throw new Error(`${name} is not there`);
    if (isTrusted(one)) throw new Error(`${name} is only for trusted lists`);
    if (wanted.has(one)) return;
    wanted.add(one);
    for (const other of one.dependencies ?? []) want(other);
  };
  for (const one of builtinScriptlets) if (one.name.endsWith(".js") && !isTrusted(one)) want(one.name);

  // The shape the engine reads.
  const all = [...wanted].map(({ name, aliases = [], dependencies = [], fn }) => ({
    name,
    aliases,
    kind: { mime: name.endsWith(".js") ? "application/javascript" : "fn/javascript" },
    content: Buffer.from(fn.toString()).toString("base64"),
    dependencies,
  }));
  const file = gzipSync(JSON.stringify(all), { level: 9 });
  writeFileSync(join(import.meta.dirname, "..", "crates", "shell", "src", "browser", "ads", "scripts.json.gz"), file);
  console.log(`${all.length} of ${builtinScriptlets.length} scripts, ${Math.round(file.length / 1024)} KB`);
} finally {
  rmSync(folder, { recursive: true, force: true });
}
