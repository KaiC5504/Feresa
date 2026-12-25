// Renders the app's icon files, the iPhone app's icon, the vector master docs/icon/feresa-logo.svg and
// 4096 px copies from the logo in logo.ts: `node tools/make-icons.mjs`, on Node 22.18 or later, which
// reads the imported logo.ts as TypeScript.
// Windows blurs any icon it has to resize, so every size it asks for at display scales from 100 to
// 400 % is drawn at exactly that size, straight from the vector, by headless Chrome or Edge.
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { crc32, deflateSync } from "node:zlib";
import { logoPath } from "../apps/desktop/src/shell/logo.ts";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const masters = join(root, "docs", "icon");
const out = join(root, "apps", "desktop", "icons");
/** The tray and window icons. */
const shared = join(root, "crates", "shell", "icons");
const phone = join(root, "ios", "App", "Assets.xcassets", "AppIcon.appiconset", "icon.png");

const INKS = { black: "#111", white: "#fff" };
const SCALES = [1, 1.25, 1.5, 1.75, 2, 2.25, 2.5, 3, 3.5, 4];
// The tray and a window's small icon are 16 px at 100 %; a taskbar button's icon is 24 px.
const OS_SIZES = [...new Set(SCALES.flatMap((scale) => [Math.round(16 * scale), Math.round(24 * scale)]))].sort(
  (a, b) => a - b,
);
const ICO_SIZES = [...new Set([...OS_SIZES, 80, 128, 256])].sort((a, b) => a - b);
const POSTER = 4096;
const PHONE = 1024;

const picture = (size, view, inside) =>
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${view} ${view}" width="${size}" height="${size}">${inside}</svg>`;
const svg = (size, ink) => picture(size, 48, `<path fill="${INKS[ink]}" d="${logoPath(size)}"/>`);

/** The logo in the middle under a small constellation, on black that lightens towards the bottom. Its outline
 * stands 32 to the right of the middle, as the moon weighs more than the star and it would look off to the left. */
function phoneSvg() {
  const joined = [[574, 122], [672, 192], [785, 143], [880, 238]];
  const faint = [
    [36, 27, 5, 0.5], [79, 6, 6, 0.4], [126, 102, 6, 0.7], [250, 36, 3, 0.3], [448, 21, 6, 0.4], [185, 187, 5, 0.3], [21, 239, 6, 0.7],
    [271, 232, 3, 0.6], [388, 163, 3, 0.6], [158, 320, 3, 0.3], [330, 92, 5, 0.5], [90, 400, 6, 0.3], [770, 54, 4, 0.3], [954, 32, 4, 0.6],
    [640, 70, 3, 0.7], [962, 330, 4, 0.4], [64, 540, 4, 0.5], [120, 842, 5, 0.4], [905, 838, 4, 0.5], [962, 690, 5, 0.4], [236, 935, 4, 0.4],
    [742, 944, 5, 0.3], [968, 482, 4, 0.6], [44, 688, 3, 0.6], [330, 812, 5, 0.5], [588, 846, 4, 0.6], [470, 960, 5, 0.35], [826, 752, 3, 0.6],
  ];
  const dots = (list) => list.map(([x, y, r, o]) => `<circle cx="${x}" cy="${y}" r="${r}" opacity="${o}"/>`).join("");
  return picture(PHONE, PHONE, `<linearGradient id="sky" x2="0" y2="1"><stop stop-color="#0a0a0a"/><stop offset="1" stop-color="#2a2a2c"/></linearGradient>
    <rect width="${PHONE}" height="${PHONE}" fill="url(#sky)"/><g fill="#fff">${dots(faint)}${dots(joined.map(([x, y]) => [x, y, 26, 0.15]))}
    <path d="M${joined.join("L")}" fill="none" stroke="#fff" stroke-width="6" opacity="0.5"/>${dots(joined.map(([x, y]) => [x, y, 11.5, 1]))}
    <path transform="translate(184 152) scale(15)" d="${logoPath(PHONE)}"/></g>`);
}

const jobs = [];
const job = (key, size, drawing) => jobs.push({ key, size, src: `data:image/svg+xml;base64,${Buffer.from(drawing).toString("base64")}` });
for (const ink of Object.keys(INKS)) {
  for (const size of OS_SIZES) job(`logo-${size}-${ink}.png`, size, svg(size, ink));
  job(`poster-${ink}`, POSTER, svg(POSTER, ink));
}
// The program file's own icon cannot follow the theme, so it is the black logo (decisions §7).
for (const size of ICO_SIZES) job(`ico-${size}`, size, svg(size, "black"));
job("phone", PHONE, phoneSvg());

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
      const context = canvas.getContext("2d");
      context.drawImage(image, 0, 0, job.size, job.size);
      done[job.key] = job.key === "phone"
        ? new Uint8Array(context.getImageData(0, 0, job.size, job.size).data.buffer).toBase64()
        : canvas.toDataURL("image/png").split(",")[1];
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

/** A PNG without the alpha channel that a browser always writes and the App Store refuses in an app icon. */
function opaquePng(size, rgba) {
  const stride = 1 + size * 3;
  const rows = Buffer.alloc(size * stride);
  for (let y = 0; y < size; y++) {
    // Each row as its difference from the one above, which packs a gradient well.
    rows[y * stride] = 2;
    for (let x = 0; x < size; x++) {
      for (let c = 0; c < 3; c++) {
        const at = (y * size + x) * 4 + c;
        rows[y * stride + 1 + x * 3 + c] = rgba[at] - (y ? rgba[at - size * 4] : 0);
      }
    }
  }
  const chunk = (type, data) => {
    const body = Buffer.concat([Buffer.from(type), data]);
    const [length, check] = [Buffer.alloc(4), Buffer.alloc(4)];
    length.writeUInt32BE(data.length);
    check.writeUInt32BE(crc32(body));
    return Buffer.concat([length, body, check]);
  };
  const header = Buffer.alloc(13);
  header.writeUInt32BE(size, 0);
  header.writeUInt32BE(size, 4);
  header.set([8, 2], 8);
  return Buffer.concat([
    Buffer.from("\x89PNG\r\n\x1a\n", "latin1"),
    chunk("IHDR", header),
    chunk("IDAT", deflateSync(rows, { level: 9 })),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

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
    writeFileSync(join(shared, key), png(key));
  }
  writeFileSync(join(out, "icon.ico"), ico(ICO_SIZES.map((size) => ({ size, data: png(`ico-${size}`) }))));
  for (const ink of Object.keys(INKS)) writeFileSync(join(masters, `feresa-logo-${POSTER}-${ink}.png`), png(`poster-${ink}`));
  writeFileSync(phone, opaquePng(PHONE, png("phone")));
  writeFileSync(join(masters, "feresa-logo.svg"), `${svg(48, "black")}\n`);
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
