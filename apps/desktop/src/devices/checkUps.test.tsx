import { cleanup, fireEvent, within } from "@solidjs/testing-library";
import { afterEach, beforeAll, beforeEach, expect, it, vi } from "vitest";
import { settle, stubLayout } from "../chat/testing";
import { checkUps } from "../dev/fixtures";
import { called, LAPTOP, open, openDevice, tiles } from "./testing";

beforeAll(stubLayout);
beforeEach(() => {
  localStorage.clear();
  localStorage.setItem("feresa.panel", "hidden");
});
afterEach(cleanup);

async function openPage(seed: Parameters<typeof open>[0] = { checkUps }) {
  const { conn, view } = await open(seed);
  fireEvent.click(view.getByRole("button", { name: "Devices" }));
  await settle();
  return { conn, view };
}

it("each_tile_says_whether_its_device_is_ready", async () => {
  const { conn } = await openPage();
  const [pc, laptop, off, mac] = tiles();
  expect([pc, laptop, mac]).toEqual(["PCReady", "Laptop3 things to fix", "MacReady"]);
  expect(off).toMatch(/^Mac miniOff · checked yesterday, /);
  // One that is off is not asked.
  expect(called(conn, "device.check_up").map((call) => call.params)).toEqual([
    { of: { type: "here" } },
    { of: { type: "paired", device_id: LAPTOP } },
    { of: { type: "mac" } },
  ]);
});

it("the_box_says_what_to_fix_first_and_keeps_the_rest_folded", async () => {
  const { conn, view } = await openPage();
  await openDevice("Laptop");
  const dialog = within(view.getByRole("dialog", { name: "Laptop" }));
  const lines = [...document.querySelectorAll(".check-line")].map((line) => line.textContent);
  expect(lines).toEqual([
    "GitHub CLI is signed outSign in with gh auth loginCopy",
    "Rust 1.92.0 is too oldLockbox needs 1.96. Update it with rustup updateCopy",
    expect.stringMatching(/^Only 9 GB free on C:/),
    expect.stringMatching(/^Python could not be checked/),
  ]);
  expect(dialog.queryByText("2.49.0")).toBeNull();
  fireEvent.click(dialog.getByRole("button", { name: "4 things are fine" }));
  dialog.getByText("2.49.0");
  const before = called(conn, "device.check_up").length;
  fireEvent.click(dialog.getByRole("button", { name: "Check again" }));
  await settle();
  expect(called(conn, "device.check_up")).toHaveLength(before + 1);
});

it("what_is_not_known_does_not_count_as_ready", async () => {
  const line = { what: "Git", state: "unknown" as const, says: "Git could not be checked", todo: "It took too long to answer." };
  await openPage({ checkUps: [{ of: { type: "here" }, reached: true, last: { checked_ms: Date.now(), lines: [line] } }] });
  expect(tiles()[0]).toBe("PC1 thing not known");
});

it("a_device_that_comes_on_is_checked", async () => {
  const { conn } = await openPage();
  const list = await conn.request("device.list", {});
  const before = called(conn, "device.check_up").length;
  const on = list.devices.map((device) => ({ ...device, online: true }));
  conn.emit("devices.changed", { ...list, devices: on });
  await vi.waitFor(() => expect(called(conn, "device.check_up")).toHaveLength(before + 1));
  expect(called(conn, "device.check_up").at(-1)!.params).toEqual({ of: { type: "paired", device_id: list.devices[1]!.id } });
});
