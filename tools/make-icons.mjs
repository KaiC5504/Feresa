// Renders the app's icon files, the vector master docs/icon/feresa-fin.svg and 4096 px copies from
// the fin in fin.ts: `node tools/make-icons.mjs`, on Node 22.18 or later, which reads the imported
// fin.ts as TypeScript.
// Windows blurs any icon it has to resize, so every size it asks for at display scales from 100 to
// 400 % is drawn at exactly that size, straight from the vector, by headless Chrome or Edge.
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { finPaths } from "../apps/desktop/src/shell/fin.ts";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const masters = join(root, "docs", "icon");
const out = join(root, "apps", "desktop", "src-tauri", "icons");
/** The tray and window icons, which both windows take from the shell they share. */
const shared = join(root, "crates", "shell", "icons");

const INKS = { black: "#111", white: "#fff" };
const SCALES = [1, 1.25, 1.5, 1.75, 2, 2.25, 2.5, 3, 3.5, 4];
// The tray and a window's small icon are 16 px at 100 %; a taskbar button's icon is 24 px.
const OS_SIZES = [...new Set(SCALES.flatMap((scale) => [Math.round(16 * scale), Math.round(24 * scale)]))].sort(
  (a, b) => a - b,
);
const ICO_SIZES = [...new Set([...OS_SIZES, 80, 128, 256])].sort((a, b) => a - b);
const POSTER = 4096;

function svg(size, ink) {
  const { fin, line } = finPaths(size);
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${size} ${size}" width="${size}" height="${size}"><g fill="${INKS[ink]}"><path d="${fin}"/><path d="${line}"/></g></svg>`;
}

const jobs = [];
const job = (key, size, ink) => jobs.push({ key, size, src: `data:image/svg+xml;base64,${Buffer.from(svg(size, ink)).toString("base64")}` });
for (const ink of Object.keys(INKS)) {
  for (const size of OS_SIZES) job(`fin-${size}-${ink}.png`, size, ink);
  job(`poster-${ink}`, POSTER, ink);
}
// The program file's own icon cannot follow the theme, so it is the black fin (decisions §7).
for (const size of ICO_SIZES) job(`ico-${size}`, size, "black");
for (const [file, size] of [["32x32.png", 32], ["128x128.png", 128], ["128x128@2x.png", 256], ["icon.png", 512]]) {
  job(file, size, "black");
}

function browser() {
  const found = [
    process.env.CHROME,
    `${process.env.ProgramFiles}/Google/Chrome/Application/chrome.exe`,
    `${process.env["ProgramFiles(x86)"]}/Google/Chrome/Application/chrome.exe`,
    `${process.env.LOCALAPPDATA}/Google/Chrome/Application/chrome.exe`,
    `${process.env.ProgramFiles}/Microsoft/Edge/Application/msedge.exe`,
    `${process.env["ProgramFiles(x86)"]}/Microsoft/Edge/Application/msedge.exe`,
    `${process.env.LOCALAPPDATA}/Microsoft/Edge/Application/msedge.exe`,
  ].find((path) => path && existsSync(path));
  if (!found) throw new Error("needs Chrome or Edge; set CHROME to its path");
  return found;
}

const page = `<!doctype html><body><script>
const jobs = ${JSON.stringify(jobs)};
(async () => {
  const done = {};
  let current = "";
  try {
    for (const job of jobs) {
      current = job.key;
      const image = new Image();
      image.src = job.src;
      await image.decode();
      const canvas = document.createElement("canvas");
      canvas.width = canvas.height = job.size;
      canvas.getContext("2d").drawImage(image, 0, 0, job.size, job.size);
      done[job.key] = canvas.toDataURL("image/png").split(",")[1];
    }
  } catch (error) {
    done.error = current + ": " + error;
  }
  const pre = document.createElement("pre");
  pre.id = "out";
  pre.textContent = JSON.stringify(done);
  document.body.append(pre);
})();
</script></body>`;

function ico(images) {
  const head = Buffer.alloc(6 + 16 * images.length);
  head.writeUInt16LE(1, 2);
  head.writeUInt16LE(images.length, 4);
  let offset = head.length;
  images.forEach(({ size, data }, i) => {
    const entry = 6 + 16 * i;
    head.writeUInt8(size >= 256 ? 0 : size, entry);
    head.writeUInt8(size >= 256 ? 0 : size, entry + 1);
    head.writeUInt16LE(1, entry + 4);
    head.writeUInt16LE(32, entry + 6);
    head.writeUInt32LE(data.length, entry + 8);
    head.writeUInt32LE(offset, entry + 12);
    offset += data.length;
  });
  return Buffer.concat([head, ...images.map((image) => image.data)]);
}

const work = mkdtempSync(join(tmpdir(), "feresa-icons-"));
try {
  const html = join(work, "render.html");
  writeFileSync(html, page);
  const run = spawnSync(
    browser(),
    [
      "--headless=new",
      "--disable-gpu",
      `--user-data-dir=${join(work, "profile")}`,
      "--virtual-time-budget=60000",
      "--dump-dom",
      pathToFileURL(html).href,
    ],
    { encoding: "utf8", maxBuffer: 256 * 1024 * 1024, timeout: 120_000 },
  );
  const match = run.stdout?.match(/<pre id="out">(.*?)<\/pre>/s);
  if (!match) {
    const why = run.error ?? `exit ${run.status}`;
    throw new Error(`the browser drew nothing (${why}):\n${run.stderr?.slice(-2000) ?? ""}`);
  }
  const done = JSON.parse(match[1]);
  if (done.error) throw new Error(`drawing failed at ${done.error}`);
  const png = (key) => Buffer.from(done[key], "base64");

  for (const { key } of jobs.filter(({ key }) => key.endsWith(".png"))) {
    writeFileSync(join(key.startsWith("fin-") ? shared : out, key), png(key));
  }
  writeFileSync(join(out, "icon.ico"), ico(ICO_SIZES.map((size) => ({ size, data: png(`ico-${size}`) }))));
  for (const ink of Object.keys(INKS)) writeFileSync(join(masters, `feresa-fin-${POSTER}-${ink}.png`), png(`poster-${ink}`));
  writeFileSync(join(masters, "feresa-fin.svg"), `${svg(48, "black")}\n`);
  console.log(`window and tray sizes: ${OS_SIZES.join(", ")}`);
  console.log(`icon.ico sizes: ${ICO_SIZES.join(", ")}`);
} finally {
  // The browser's helpers can hold the profile for a moment after it exits.
  try {
    rmSync(work, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
  } catch (error) {
    console.warn(`could not remove ${work}: ${error.message}`);
  }
}
