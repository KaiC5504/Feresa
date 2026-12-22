import type { DiskEntry, DiskListing, OpenedPicker, PickerShell, PickKind } from "../shell/host";

const HOME = "C:\\Users\\me";
const HOUR = 3_600_000;
const NOW = Date.now();
/** A folder ends in a slash; a repository in "/.git". A file's figures are its bytes and its age in hours. */
const DISK: Record<string, string[]> = {
  "C:\\": ["Program Files/", "Users/", "Windows/"],
  "C:\\Users": ["me/"],
  [HOME]: ["Desktop/", "Documents/", "Downloads/", "Pictures/", ".gitconfig 412 900"],
  [`${HOME}\\Desktop`]: ["notes.txt 900 3"],
  [`${HOME}\\Documents`]: ["Invoices/", "Plan 2027.docx 34816 240", "Budget.xlsx 22528 310", "AuthKey_AB12CD34EF.p8 257 400", "Feresa Push Key.p8 257 420"],
  [`${HOME}\\Downloads`]: [
    "Fonts/",
    "export mock-up.png 446464 1",
    "brief.pdf 1258291 27",
    "session.log 245760 30",
    "icons.zip 3565158 130",
    "demo.mp4 50331648 150",
    "colours.svg 6144 2",
    "a very long file name that does not fit on one line of the list whatever its width.pdf 317440 260",
  ],
  [`${HOME}\\Pictures`]: ["Screenshots/"],
  [`${HOME}\\Pictures\\Screenshots`]: ["Screenshot 101530.png 294912 1", "Screenshot 224102.png 308224 14"],
  "D:\\": ["Repos/", "Many files/"],
  "D:\\Repos": ["Apps/", "Tools/"],
  "D:\\Repos\\Apps": ["Atlas/.git", "Feresa/.git", "Kite/.git", "Old experiments/", "Sona/.git", "README.md 2048 400"],
  "D:\\Repos\\Apps\\Sona": ["docs/", "src/", "README.md 5120 90", "package.json 2150 90"],
  "D:\\Many files": Array.from({ length: 5000 }, (_, i) => `file ${i + 1}.txt ${i * 100} ${i}`),
};

function entry(folder: string, line: string): DiskEntry {
  const [, file, size, age] = /^(.*) (\d+) (\d+)$/.exec(line) ?? [];
  const name = file ?? line.slice(0, line.indexOf("/"));
  return {
    name,
    path: folder.endsWith("\\") ? folder + name : `${folder}\\${name}`,
    folder: file === undefined,
    repository: line.endsWith("/.git"),
    modified_ms: NOW - Number(age ?? 48) * HOUR,
    ...(size === undefined ? {} : { size: Number(size) }),
  };
}

const places: OpenedPicker["places"] = [
  { kind: "home", path: HOME },
  { kind: "desktop", path: `${HOME}\\Desktop` },
  { kind: "documents", path: `${HOME}\\Documents` },
  { kind: "downloads", path: `${HOME}\\Downloads` },
  { kind: "screenshots", path: `${HOME}\\Pictures\\Screenshots` },
];

function read(asked: string): DiskListing {
  const plain = asked.trim().replaceAll('"', "").replaceAll("/", "\\");
  const path = /^[a-z]:\\?$/i.test(plain) ? `${plain[0]}:\\` : plain.replace(/\\+$/, "");
  const find = (wanted: string) => Object.keys(DISK).find((folder) => folder.toLowerCase() === wanted.toLowerCase());
  const folder = find(path);
  if (folder !== undefined) return { path: folder, entries: DISK[folder]!.map((line) => entry(folder, line)) };
  const cut = path.lastIndexOf("\\");
  const parent = find(path.slice(0, cut)) ?? find(path.slice(0, cut + 1));
  const entries = parent === undefined ? [] : DISK[parent]!.map((line) => entry(parent, line));
  const found = entries.find((e) => e.path.toLowerCase() === path.toLowerCase());
  if (parent === undefined || found === undefined) throw new Error(`${path} could not be opened: The system cannot find the path specified.`);
  return found.folder ? { path: found.path, entries: [] } : { path: parent, entries, file: found.path };
}

/** A made-up disk for a plain browser and the tests; it answers as the shell does. */
export function createFakeDisk(): PickerShell & { finished: string[][]; closed: number[] } {
  const finished: string[][] = [];
  const closed: number[] = [];
  let id = 0;
  let shown = new Set<string>();
  let kind: PickKind = "files";
  return {
    finished,
    closed,
    async openPicker(asked) {
      kind = asked;
      shown = new Set();
      return { id: ++id, places, drives: ["C:\\", "D:\\"] };
    },
    async listFolder(_id, asked) {
      const found = read(asked);
      for (const path of kind === "folder" ? [found.path] : found.entries.map((e) => e.path)) shown.add(path);
      return found;
    },
    async finishPicker(_id, paths) {
      if (!paths.every((path) => shown.has(path))) throw new Error("Feresa takes only what its picker showed.");
      finished.push(paths);
    },
    async closePicker(which) {
      closed.push(which);
    },
  };
}
