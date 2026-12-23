// Switches that Electron keeps in its own program file, for whoever packs it.

import { readFileSync, writeFileSync } from "node:fs";

const SENTINEL = "dL7pKGdnNz796PbbjQWNKmHXBZaB9tsX";
const LOCAL_FILES_READ_EACH_OTHER = 7;

/** Without this a local page may read every other file of this computer by `fetch` or through a frame. */
export function closeLocalFiles(program) {
  const bytes = readFileSync(program);
  const at = bytes.indexOf(SENTINEL);
  if (at < 0) throw new Error(`${program} has no switches`);
  const [version, count] = bytes.subarray(at + SENTINEL.length);
  const place = at + SENTINEL.length + 2 + LOCAL_FILES_READ_EACH_OTHER;
  if (version !== 1 || count <= LOCAL_FILES_READ_EACH_OTHER || !"01".includes(String.fromCharCode(bytes[place]))) throw new Error("Electron's switches are not where they were");
  bytes[place] = "0".charCodeAt(0);
  writeFileSync(program, bytes);
}
