import { describe, expect, it } from "vitest";
import type { DiskEntry } from "../shell/host";
import { crumbs, firstSort, keptEntries, matched, parentOf, samePath, shownDate, shownSize, sorted } from "./listing";

const file = (name: string, size = 0, modified_ms = 0): DiskEntry => ({ name, path: `D:\\${name}`, folder: false, repository: false, size, modified_ms });
const folder = (name: string, modified_ms = 0): DiskEntry => ({ name, path: `D:\\${name}`, folder: true, repository: false, modified_ms });
const names = (entries: DiskEntry[]) => entries.map((e) => e.name);

describe("listing", () => {
  it("crumbs_start_at_the_drive_or_the_share", () => {
    expect(crumbs(String.raw`D:\Repos\Apps`)).toEqual([
      { name: "D:", path: "D:\\" },
      { name: "Repos", path: String.raw`D:\Repos` },
      { name: "Apps", path: String.raw`D:\Repos\Apps` },
    ]);
    expect(crumbs(String.raw`\\nas\share\media`).map((c) => c.path)).toEqual([String.raw`\\nas\share`, String.raw`\\nas\share\media`]);
    expect(parentOf(String.raw`D:\Repos`)).toBe("D:\\");
    expect(parentOf("D:\\")).toBeUndefined();
    expect(parentOf(String.raw`\\nas\share`)).toBeUndefined();
    expect(parentOf("")).toBeUndefined();
  });

  it("paths_differing_in_case_or_a_last_slash_are_one", () => {
    expect(samePath("D:\\", "d:")).toBe(true);
    expect(samePath(String.raw`D:\Repos`, "d:\\repos\\")).toBe(true);
    expect(samePath(String.raw`D:\Repos`, String.raw`D:\Repo`)).toBe(false);
  });

  it("folders_come_first_and_numbers_count_as_numbers", () => {
    const entries = [file("shot 10.png", 5, 1), file("Shot 2.png", 9, 3), folder("zebra", 1), folder("Apple", 2)];
    expect(names(sorted(entries, { by: "name", down: false }))).toEqual(["Apple", "zebra", "Shot 2.png", "shot 10.png"]);
    expect(names(sorted(entries, { by: "name", down: true }))).toEqual(["zebra", "Apple", "shot 10.png", "Shot 2.png"]);
    expect(names(sorted(entries, { by: "modified", down: true }))).toEqual(["Apple", "zebra", "Shot 2.png", "shot 10.png"]);
    expect(names(sorted(entries, { by: "size", down: false }))).toEqual(["Apple", "zebra", "shot 10.png", "Shot 2.png"]);
  });

  it("downloads_and_screenshots_start_newest_first", () => {
    const places = [{ kind: "downloads", path: String.raw`C:\Users\me\Downloads` }, { kind: "documents", path: String.raw`C:\Users\me\Documents` }] as const;
    expect(firstSort(String.raw`c:\users\me\downloads`, places)).toEqual({ by: "modified", down: true });
    expect(firstSort(String.raw`C:\Users\me\Documents`, places)).toEqual({ by: "name", down: false });
  });

  it("dates_and_sizes_read_short", () => {
    const now = new Date(2026, 11, 22, 15, 0).getTime();
    expect(shownDate(new Date(2026, 11, 22, 9, 5).getTime(), now)).toBe("Today 09:05");
    expect(shownDate(new Date(2026, 11, 21, 23, 59).getTime(), now)).toBe("Yesterday 23:59");
    expect(shownDate(new Date(2026, 2, 3).getTime(), now)).toBe("3 Mar");
    expect(shownDate(new Date(2024, 2, 3).getTime(), now)).toBe("3 Mar 2024");
    expect(shownDate(undefined, now)).toBe("");
    expect([0, 1023, 1024, 421_888, 1_048_000, 1_258_291, 50_331_648, 3 * 1024 ** 4].map(shownSize)).toEqual([
      "0 B", "1023 B", "1 KB", "412 KB", "1023 KB", "1.2 MB", "48 MB", "3.0 TB",
    ]);
  });

  it("an_entry_that_has_not_changed_stays_the_same_object", () => {
    const before = [file("same.txt", 5, 1), file("grown.txt", 5, 1), file("gone.txt")];
    const found = keptEntries(before, [file("same.txt", 5, 1), file("grown.txt", 6, 1), file("new.txt")]);
    expect(found[0]).toBe(before[0]);
    expect(found[1]).not.toBe(before[1]);
    expect(names(found)).toEqual(["same.txt", "grown.txt", "new.txt"]);
  });

  it("the_match_is_cut_out_as_it_is_written", () => {
    expect(matched("Mock-Up.png", "mock")).toEqual(["", "Mock", "-Up.png"]);
    expect(matched("plan", "")).toEqual(["plan", "", ""]);
  });
});
