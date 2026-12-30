import { cleanup, fireEvent, render, waitFor, within } from "@solidjs/testing-library";
import { afterEach, beforeAll, beforeEach, describe, expect, it } from "vitest";
import { App } from "../App";
import { settle, stubLayout } from "../chat/testing";
import { ConnectionContext, RpcFailure } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { createFakeDisk } from "../dev/fakeDisk";
import { fixtures } from "../dev/fixtures";
import type { Devices } from "../protocol/Devices";
import type { FilesSent } from "../protocol/FilesSent";
import type { FilesSentState } from "../protocol/FilesSentState";
import type { LocalFiles } from "../protocol/LocalFiles";
import type { PairedPhone } from "../protocol/PairedPhone";
import { called, LAPTOP, openDevice, tiles } from "./testing";

beforeAll(stubLayout);
beforeEach(() => {
  localStorage.clear();
  localStorage.setItem("feresa.panel", "hidden");
});
afterEach(cleanup);

const LOCAL: Record<string, LocalFiles> = {
  feresa: {
    files: [
      { path: ".env", bytes: 1024, state: "newer", there: "old" },
      { path: "local/settings.json", bytes: 2048, state: "both", there: "theirs" },
      { path: "notes.md", bytes: 3072, state: "new" },
    ],
    folders: ["node_modules", "target"],
    left_out: ["app.key (a key or certificate)"],
  },
  canvasalert: {
    files: [{ path: ".env", bytes: 1024, state: "new" }],
    folders: [],
    left_out: ["app.key (a key or certificate)"],
    missing_project: { bytes: 214_000_000, folder: "D:\\Repos\\CanvasAlert" },
  },
};

const laptop = (more: object = {}): Devices => ({
  name: "PC",
  kind: "desktop",
  linked: true,
  addresses: [],
  devices: [{ id: LAPTOP, name: "Laptop", kind: "laptop", online: true, ...more }],
});

const iphone = (files?: FilesSent): PairedPhone => ({ id: "phone", name: "iPhone", paired_ms: 1, link: "away", files });

async function openPage(devices = laptop(), localFiles = LOCAL, phones: PairedPhone[] = []) {
  const conn = createFakeConnection({ ...structuredClone(fixtures), devices, localFiles, phone: { phones } });
  const disk = createFakeDisk();
  const view = render(() => (
    <ConnectionContext.Provider value={conn}>
      <App disk={disk} />
    </ConnectionContext.Provider>
  ));
  await settle();
  await settle();
  fireEvent.click(view.getByRole("button", { name: "Devices" }));
  await settle();
  const press = async (name: string | RegExp) => {
    fireEvent.click(within(view.getByRole("region", { name: "Devices" })).getByRole("button", { name }));
    await settle();
    await settle();
  };
  const says = async (state: FilesSentState) => {
    if (document.querySelector(".device-dialog") === null) await openDevice("Laptop");
    conn.emit("devices.changed", laptop({ files: { count: 3, to: "Feresa", state } }));
    await settle();
    return document.querySelector(".device-files")!.textContent;
  };
  const sent = () => called(conn, "device.send_files").map((call) => call.params);
  return { conn, view, press, says, sent };
}

const rows = () => [...document.querySelectorAll(".send-row")].map((row) => row.textContent);

describe("sending files to a device", () => {
  it("each_project_says_what_it_has_that_the_device_lacks", async () => {
    const { press } = await openPage();
    expect(rows()).toEqual([]);
    await openDevice("Laptop");
    expect(rows()[0]).toBe("Feresa2 files, 4 KB · 1 changed on bothSend");
    expect(rows()).toContain("CanvasAlertNot there yetSend it there…");
    expect(rows().at(-1)).toBe("Other filesChoose…");
    expect(document.querySelector(".send-rest")!.textContent).toBe("1 project up to date");
    await press("Close");
    expect(rows()).toEqual([]);
  });

  it("what_is_newer_here_goes_along_unasked", async () => {
    const { press, sent } = await openPage();
    await openDevice("Laptop");
    await press("Send Feresa's files");
    const files = [{ path: ".env", replaces: "old" }, { path: "notes.md" }];
    expect(sent()).toEqual([{ device_id: LAPTOP, to: { type: "project", project_id: "feresa" }, files }]);
  });

  it("only_a_file_the_owner_ticks_may_replace_a_changed_one", async () => {
    const { view, press, sent } = await openPage();
    await openDevice("Laptop");
    await press(/^Feresa/);
    const file = () => view.getByRole("checkbox", { name: /settings\.json/ });
    expect(file().getAttribute("aria-checked")).toBe("false");
    expect(file().textContent).toContain("Changed on both");
    fireEvent.click(file());
    expect(file().textContent).toContain("Replaces the one there");
    fireEvent.click(view.getByRole("checkbox", { name: /notes\.md/ }));
    expect(document.querySelector(".send-files")!.textContent).toContain(
      "node_modules and target stay here.Never sent: app.key (a key or certificate).",
    );
    await press("Send Feresa's files");
    expect(sent()[0]).toMatchObject({
      files: [
        { path: ".env", replaces: "old" },
        { path: "local/settings.json", replaces: "theirs" },
      ],
    });
  });

  it("a_file_the_owner_unticked_stays_unticked_after_a_batch", async () => {
    const { view, press, says, sent } = await openPage();
    await openDevice("Laptop");
    await press(/^Feresa/);
    fireEvent.click(view.getByRole("checkbox", { name: /notes\.md/ }));
    await press("Send Feresa's files");
    await says({ type: "stopped" });
    await says({ type: "done", ended_ms: 0, placed: 1, notes: [] });
    await settle();
    await press("Send Feresa's files");
    expect(sent().map((it) => (it as { files: unknown }).files)).toEqual([[{ path: ".env", replaces: "old" }], [{ path: ".env", replaces: "old" }]]);
  });

  it("agreeing_to_replace_one_version_says_nothing_of_the_next", async () => {
    const theirs = structuredClone(LOCAL);
    const { view, press, says } = await openPage(laptop(), theirs);
    await openDevice("Laptop");
    await press(/^Feresa/);
    const box = () => view.getByRole("checkbox", { name: /settings\.json/ }).getAttribute("aria-checked");
    fireEvent.click(view.getByRole("checkbox", { name: /settings\.json/ }));
    expect(box()).toBe("true");
    theirs.feresa!.files[1]!.there = "changed again";
    await says({ type: "done", ended_ms: 0, placed: 1, notes: [] });
    await settle();
    expect(box()).toBe("false");
  });

  it("a_project_with_only_a_key_says_the_key_stays", async () => {
    const key = { files: [], folders: ["target"], left_out: ["app.key (a key or certificate)"] };
    const { press } = await openPage(laptop(), { ...LOCAL, canvasalert: key });
    await openDevice("Laptop");
    expect(rows()).toContain("CanvasAlertNothing to send. Never sent: app.key (a key or certificate).");
  });

  it("a_project_that_is_not_there_goes_only_once_the_owner_agreed", async () => {
    const { conn, view, press } = await openPage();
    const asked = () => called(conn, "device.send_project").map((call) => call.params);
    await openDevice("Laptop");
    await press("Send CanvasAlert there");
    const folder = view.getByRole<HTMLInputElement>("textbox", { name: "214 MB would go to" });
    expect(folder.value).toBe("D:\\Repos\\CanvasAlert");
    expect(asked()).toEqual([]);
    fireEvent.input(folder, { target: { value: "  " } });
    expect(view.getByRole<HTMLButtonElement>("button", { name: "Send CanvasAlert" }).disabled).toBe(true);
    fireEvent.input(folder, { target: { value: "E:\\Work\\CanvasAlert" } });
    await press("Send CanvasAlert");
    expect(asked()).toEqual([{ device_id: LAPTOP, project_id: "canvasalert", folder: "E:\\Work\\CanvasAlert" }]);
    await waitFor(() => expect(rows()).toContain("CanvasAlert1 file, 1 KBSend"), { timeout: 10_000 });
    expect(document.querySelector(".device-files")!.textContent).toMatch(/^Sent CanvasAlert to Laptop, today/);
  });

  it("a_project_on_its_way_is_named_and_can_be_cancelled", async () => {
    const { conn, view, press } = await openPage();
    const says = async (state: FilesSentState) => {
      conn.emit("devices.changed", laptop({ files: { count: 1, to: "CanvasAlert", whole_project: true, state } }));
      await settle();
      return document.querySelector(".device-files")!.textContent;
    };
    await openDevice("Laptop");
    expect(await says({ type: "packing" })).toBe("Packing CanvasAlert for LaptopCancel");
    expect(view.getByRole<HTMLButtonElement>("button", { name: "Send CanvasAlert there" }).disabled).toBe(true);
    expect(await says({ type: "sending", sent: 1_048_576, total: 2_097_152 })).toBe("Sending CanvasAlert to Laptop, 1.0 MB of 2.0 MBCancel");
    expect(await says({ type: "placing" })).toBe("Putting CanvasAlert in place");
    const compared = called(conn, "device.local_files").length;
    expect(await says({ type: "failed", why: "Laptop stopped answering." })).toBe("CanvasAlert did not go through. Laptop stopped answering.");
    expect(called(conn, "device.local_files").length).toBeGreaterThan(compared);
  });

  it("the_picker_stays_shut_once_the_owner_has_left", async () => {
    const { conn, view, press } = await openPage();
    const request = conn.request.bind(conn);
    let answer = () => {};
    conn.request = async (method, params) => {
      if (method === "device.folders") await new Promise<void>((done) => (answer = done));
      return request(method, params);
    };
    await openDevice("Laptop");
    await press("Choose other files");
    expect((view.getByRole("button", { name: "Choose other files" }) as HTMLButtonElement).disabled).toBe(true);
    await press("Close");
    answer();
    await settle();
    await settle();
    expect(view.queryByRole("dialog")).toBeNull();
  });

  it("other_files_go_to_a_folder_picked_on_the_device", async () => {
    const { view, press, sent } = await openPage();
    await openDevice("Laptop");
    await press("Choose other files");
    const picker = within(await view.findByRole("dialog", { name: "Files to send to Laptop" }));
    expect(document.querySelector(".disk-lands")!.textContent).toBe("Lands in Downloads on LaptopChange…");
    fireEvent.click(picker.getByRole("option", { name: /brief\.pdf/ }));

    fireEvent.click(picker.getByRole("button", { name: "Change…" }));
    const there = within(await view.findByRole("dialog", { name: "A folder on Laptop" }));
    fireEvent.click(there.getByRole("button", { name: "Documents" }));
    await settle();
    fireEvent.click(there.getByRole("option", { name: /Plans/ }));
    await settle();
    fireEvent.click(there.getByRole("button", { name: "Use this folder" }));
    await settle();
    expect(view.queryByRole("dialog", { name: "A folder on Laptop" })).toBeNull();
    expect(document.querySelector(".disk-lands")!.textContent).toBe("Lands in Plans on LaptopChange…");

    fireEvent.click(picker.getByRole("button", { name: "Send" }));
    await settle();
    await settle();
    const to = { type: "folder", path: "C:\\Users\\laptop\\Documents\\Plans" };
    await waitFor(() => expect(sent()).toHaveLength(1));
    expect(sent()).toEqual([{ device_id: LAPTOP, to, files: [{ path: "C:\\Users\\me\\Downloads\\brief.pdf" }] }]);
  });

  it("the_box_says_how_the_files_go", async () => {
    const { conn, view, press, says } = await openPage();
    expect(await says({ type: "sending", sent: 2_097_152, total: 6_291_456 })).toBe(
      "Sending 3 files to Feresa, 2.0 MB of 6.0 MBCancel",
    );
    expect(tiles()[1]).toBe("LaptopSending");
    expect((view.getByRole("button", { name: "Send Feresa's files" }) as HTMLButtonElement).disabled).toBe(true);
    await press("Cancel");
    expect(called(conn, "device.stop_files")).toHaveLength(1);
    expect(await says({ type: "placing" })).toBe("Putting 3 files in place");
    const ended_ms = new Date().setHours(9, 5, 0, 0);
    const notes = ["The old .env of Laptop is in its Recycle Bin."];
    const compared = called(conn, "device.local_files").length;
    expect(await says({ type: "done", ended_ms, placed: 3, notes })).toBe(`Sent 3 files to Feresa, today, 09:05.${notes[0]}`);
    expect(called(conn, "device.local_files").length).toBeGreaterThan(compared);
    expect(await says({ type: "done", ended_ms, placed: 1, notes: [] })).toBe("Sent 1 of 3 files to Feresa, today, 09:05.");
    expect(await says({ type: "stopped" })).toBe("Cancelled. Nothing was changed on Laptop.");
    expect(await says({ type: "failed", why: "Laptop stopped answering." })).toBe(
      "The files for Feresa did not go through. Laptop stopped answering.",
    );
    expect(tiles()[1]).toBe("LaptopFiles not sent");
    const files = { count: 3, to: "Feresa", state: { type: "failed", why: "Laptop stopped answering." } };
    conn.emit("devices.changed", laptop({ online: false, files }));
    await settle();
    expect(tiles()[1]).toBe("LaptopOff");
  });

  it("a_device_that_is_off_takes_none", async () => {
    const { view } = await openPage(laptop({ online: false }));
    await openDevice("Laptop");
    expect(view.queryByRole("group", { name: "Send files to Laptop" })).toBeNull();
    expect(rows()).toEqual([]);
  });

  it("a_refusal_is_said_where_it_was_asked_for", async () => {
    const { conn, view, press } = await openPage();
    await openDevice("Laptop");
    const request = conn.request.bind(conn);
    conn.request = async (method, params) => {
      if (method === "device.send_files") throw new RpcFailure("conflict", "Files are on their way to Laptop already.");
      return request(method, params);
    };
    await press("Send Feresa's files");
    expect(view.getByRole("alert").textContent).toBe("Files are on their way to Laptop already.");
  });
});

describe("sending files to an iPhone", () => {
  const open = async () => {
    const page = await openPage(laptop(), LOCAL, [iphone()]);
    await openDevice("iPhone");
    return page;
  };

  it("files_go_to_a_phone_that_is_away_and_name_no_folder", async () => {
    const { conn, view, press } = await open();
    await press("Send files to iPhone");
    const picker = within(await view.findByRole("dialog", { name: "Files to send to iPhone" }));
    expect(document.querySelector(".disk-lands")).toBeNull();
    fireEvent.click(picker.getByRole("option", { name: /brief\.pdf/ }));
    fireEvent.click(picker.getByRole("button", { name: "Send" }));
    const line = () => document.querySelector(".device-files")?.textContent;
    await waitFor(() => expect(line()).toBe("1 file waits until Feresa is opened on iPhoneCancel"));
    const files = ["C:\\Users\\me\\Downloads\\brief.pdf"];
    expect(called(conn, "phone.send_files").map((call) => call.params)).toEqual([{ phone_id: "phone", files }]);
    // More of them join those that wait.
    expect((view.getByRole("button", { name: "Send files to iPhone" }) as HTMLButtonElement).disabled).toBe(false);
    await press("Cancel");
    expect(called(conn, "phone.stop_files")).toHaveLength(1);
    expect(line()).toBe("Cancelled. Nothing was changed on iPhone.");
  });

  it("the_box_of_a_phone_says_how_the_files_go", async () => {
    const { conn, view } = await open();
    const says = async (state: FilesSentState) => {
      conn.emit("phone.changed", { phones: [iphone({ count: 2, to: "the Feresa folder", state })] });
      await settle();
      return document.querySelector(".device-files")!.textContent;
    };
    expect(await says({ type: "sending", sent: 1_048_576, total: 2_097_152 })).toBe("Sending 2 files to the Feresa folder, 1.0 MB of 2.0 MBCancel");
    expect((view.getByRole("button", { name: "Send files to iPhone" }) as HTMLButtonElement).disabled).toBe(true);
    expect(await says({ type: "failed", why: "a.txt changed." })).toBe("The files for the Feresa folder did not go through. a.txt changed.");
  });

  it("a_refusal_is_said_under_the_phone", async () => {
    const { conn, view, press } = await open();
    const request = conn.request.bind(conn);
    conn.request = async (method, params) => {
      if (method === "phone.send_files") throw new RpcFailure("bad_request", "app.key is never sent.");
      return request(method, params);
    };
    await press("Send files to iPhone");
    const picker = within(await view.findByRole("dialog", { name: "Files to send to iPhone" }));
    fireEvent.click(picker.getByRole("option", { name: /brief\.pdf/ }));
    fireEvent.click(picker.getByRole("button", { name: "Send" }));
    expect((await view.findByRole("alert")).textContent).toBe("app.key is never sent.");
  });
});
