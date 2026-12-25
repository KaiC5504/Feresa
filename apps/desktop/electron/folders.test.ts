import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, expect, test } from "vitest";
import { bringPages, folderBeside, folderNow, stayBeside } from "./folders";

let data: string;
beforeEach(() => {
  data = mkdtempSync(join(tmpdir(), "feresa-folders-"));
  store("electron", "from the first");
  writeFileSync(join(data, "electron", "Local State"), "keys");
});
afterEach(() => rmSync(data, { recursive: true, force: true }));

const site = (folder: string) => join(data, folder, "Partitions", "pages", "site");
function store(folder: string, what: string) {
  mkdirSync(join(data, folder, "Partitions", "pages"), { recursive: true });
  writeFileSync(site(folder), what);
}

test("a window that comes beside another gets a folder of its own, and the pages' files once the other has gone", () => {
  expect(folderNow(data)).toBe(join(data, "electron"));
  expect(folderBeside(data)).toBe(join(data, "electron-2"));
  expect(readFileSync(join(data, "electron-2", "Local State"), "utf8")).toBe("keys");
  // One that fails before it shows leaves everything as it was.
  expect(folderNow(data)).toBe(join(data, "electron"));

  stayBeside(data);
  expect(folderNow(data)).toBe(join(data, "electron-2"));
  expect(existsSync(site("electron"))).toBe(true);
  expect(() => folderBeside(data)).toThrow("have not come over");

  bringPages(data);
  expect(readFileSync(site("electron-2"), "utf8")).toBe("from the first");
  expect(existsSync(join(data, "electron"))).toBe(false);
  expect(folderNow(data)).toBe(join(data, "electron-2"));

  expect(folderBeside(data)).toBe(join(data, "electron"));
});

test("what the pages stored since takes the place of what Chromium made in the new folder", () => {
  folderBeside(data);
  stayBeside(data);
  store("electron-2", "made empty");
  bringPages(data);
  expect(readFileSync(site("electron-2"), "utf8")).toBe("from the first");
  store("electron-2", "newer");
  bringPages(data);
  expect(readFileSync(site("electron-2"), "utf8")).toBe("newer");
});

test("files of pages that nothing knows of are put aside, not deleted", () => {
  store("electron-2", "unknown");
  folderBeside(data);
  expect(readFileSync(site("electron-2.old"), "utf8")).toBe("unknown");
});
