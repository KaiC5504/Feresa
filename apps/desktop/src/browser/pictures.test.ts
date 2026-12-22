import "fake-indexeddb/auto";
import { describe, expect, it, vi } from "vitest";

/** The module afresh, as a new window loads it. */
const fresh = async () => {
  vi.resetModules();
  return (await import("./pictures")).createPictures();
};

describe("kept pictures", () => {
  it("only_the_newest_12_are_kept_and_a_new_window_finds_them", async () => {
    vi.spyOn(Date, "now").mockImplementation(((at) => () => ++at)(0));
    const { stills } = await fresh();
    for (let n = 1; n <= 14; n++) await stills.keep(`http://localhost/${n}`, `picture ${n}`);
    expect(stills.of("http://localhost/2")).toBeUndefined();

    const again = (await fresh()).stills;
    again.of("http://localhost/3");
    await vi.waitFor(() => expect(again.of("http://localhost/3")).toBe("picture 3"));
    expect(again.of("http://localhost/14")).toBe("picture 14");
    expect(again.of("http://localhost/2")).toBeUndefined();

    await again.forget((key) => key === "http://localhost/3");
    const last = (await fresh()).stills;
    await last.keep("http://localhost/new", "new");
    expect(last.of("http://localhost/3")).toBeUndefined();
    expect(last.of("http://localhost/4")).toBe("picture 4");
  });
});
