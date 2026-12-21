import { describe, expect, it } from "vitest";
import { shownPath } from "./paths";

describe("paths", () => {
  it("a_path_inside_the_project_shows_relative", () => {
    expect(shownPath("D:/Repos/Apps/Kazumi/test/ci/test_testflight.py", "D:/Repos/Apps/Kazumi")).toBe("test/ci/test_testflight.py");
    expect(shownPath("D:\\Repos\\Apps\\Kazumi\\lib\\main.dart", "D:\\Repos\\Apps\\Kazumi\\")).toBe("lib/main.dart");
    expect(shownPath("src/github/client.rs", "D:\\Repos\\Apps\\Feresa")).toBe("src/github/client.rs");
    expect(shownPath("D:/Repos/Apps/Kazumi/", "D:\\Repos\\Apps\\Kazumi")).toBe(".");
  });

  it("a_path_outside_the_project_stays_full", () => {
    expect(shownPath("D:\\Repos\\Apps\\Feresa\\notes.md", "D:\\Repos\\Apps\\Kazumi")).toBe("D:\\Repos\\Apps\\Feresa\\notes.md");
    // A sibling whose name only starts with the folder's name is outside it.
    expect(shownPath("D:/Repos/Apps/Kazumi-wt/a.txt", "D:/Repos/Apps/Kazumi")).toBe("D:/Repos/Apps/Kazumi-wt/a.txt");
    expect(shownPath("D:/Repos/Apps/Kazumi/a.txt", undefined)).toBe("D:/Repos/Apps/Kazumi/a.txt");
  });

  it("windows_paths_match_any_case_and_slash", () => {
    expect(shownPath("d:/repos/apps/kazumi/Test/CI/x.py", "D:\\Repos\\Apps\\Kazumi")).toBe("Test/CI/x.py");
    expect(shownPath("D:\\REPOS\\Apps\\Kazumi/test\\ci/x.py", "d:/repos/apps/kazumi/")).toBe("test/ci/x.py");
    expect(shownPath("\\\\?\\D:\\Repos\\Apps\\Kazumi\\x.py", "D:\\Repos\\Apps\\Kazumi")).toBe("x.py");
  });
});
