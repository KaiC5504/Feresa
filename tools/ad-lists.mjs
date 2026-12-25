// Fetches the ad lists that Feresa ships, for a first start and a PC without a network: node tools/ad-lists.mjs

import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { gzipSync } from "node:zlib";

const folder = join(import.meta.dirname, "..", "crates", "shell", "src", "browser", "ads");
const LISTS = {
  easylist: "https://easylist.to/easylist/easylist.txt",
  ublock: "https://ublockorigin.github.io/uAssets/filters/filters.min.txt",
  unbreak: "https://ublockorigin.github.io/uAssets/filters/unbreak.min.txt",
  "quick-fixes": "https://ublockorigin.github.io/uAssets/filters/quick-fixes.min.txt",
};

for (const [name, address] of Object.entries(LISTS)) {
  const answer = await fetch(address);
  const text = await answer.text();
  if (!answer.ok || !text.includes("! Title: ")) throw new Error(`${address} answered ${answer.status} and no list`);
  const packed = gzipSync(text, { level: 9 });
  writeFileSync(join(folder, `${name}.txt.gz`), packed);
  console.log(`${name}: ${text.split("\n").length} lines, ${Math.round(packed.length / 1024)} KB`);
}
