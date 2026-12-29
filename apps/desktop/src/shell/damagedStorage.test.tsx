import { createRoot } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createFakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import { createHosts } from "../ssh/hosts";
import { createResizable } from "./resize";

beforeEach(() => localStorage.clear());
afterEach(() => vi.restoreAllMocks());

const widthFrom = (kept: string | undefined) => {
  if (kept !== undefined) localStorage.setItem("w", kept);
  return createRoot((dispose) => {
    const { width } = createResizable({ key: "w", min: 200, max: 480, initial: 280, edge: "right" });
    dispose();
    return width();
  });
};

describe("a kept width", () => {
  it("is_used_within_its_limits", () => {
    expect(widthFrom("312")).toBe(312);
    expect(widthFrom("312.6")).toBe(313);
    expect(widthFrom("20")).toBe(200);
    expect(widthFrom("9000")).toBe(480);
  });

  it("that_is_missing_or_damaged_gives_the_first_one", () => {
    for (const kept of [undefined, "", "0", "-5", "NaN", "wide", "null", "{", "{}"]) expect([kept, widthFrom(kept)]).toEqual([kept, 280]);
  });

  it("that_cannot_be_read_gives_the_first_one", () => {
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("blocked");
    });
    expect(widthFrom(undefined)).toBe(280);
  });
});

describe("the hosts used last", () => {
  it("are_forgotten_when_what_was_kept_is_damaged_and_kept_again_with_the_next_one", async () => {
    for (const kept of ["{", "null", "7", '"vps"', "[1]", '{"vps":"yesterday"}']) {
      localStorage.setItem("feresa.hosts", kept);
      await createRoot(async (dispose) => {
        const hosts = createHosts(createFakeConnection(fixtures));
        await vi.waitFor(() => expect(hosts.names().length).toBeGreaterThan(1));
        expect([kept, hosts.names()]).toEqual([kept, ["vps", "backup-box", "media-box"]]);
        hosts.opened("backup-box");
        expect(hosts.names()[0]).toBe("backup-box");
        expect(Object.keys(JSON.parse(localStorage.getItem("feresa.hosts")!))).toEqual(["backup-box"]);
        dispose();
      });
    }
  });

  it("still_open_when_nothing_can_be_kept", () => {
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("full");
    });
    createRoot((dispose) => {
      createHosts(createFakeConnection(fixtures)).opened("vps");
      dispose();
    });
  });
});
