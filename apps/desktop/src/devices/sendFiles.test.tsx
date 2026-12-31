import { cleanup, fireEvent, render, waitFor, within } from "@solidjs/testing-library";
import { afterEach, beforeAll, beforeEach, describe, expect, it } from "vitest";
import { App } from "../App";
import { settle, stubLayout } from "../chat/testing";
import { ConnectionContext, RpcFailure } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { createFakeDisk } from "../dev/fakeDisk";
import { fixtures } from "../dev/fixtures";
import type { DefaultBranch } from "../protocol/DefaultBranch";
import type { DefaultBranches } from "../protocol/DefaultBranches";
import type { DefaultBranchState } from "../protocol/DefaultBranchState";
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
    left_out: ["shared (a link)"],
    only_there: [],
  },
  canvasalert: {
    files: [{ path: ".env", bytes: 1024, state: "new" }],
    folders: [],
    left_out: [],
    only_there: [],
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

const branch = (state: DefaultBranchState): DefaultBranch => ({ branch: "main", remote: "GitHub", state });
const SAME = branch({ type: "same" });

async function openPage(
  devices = laptop(),
  localFiles = LOCAL,
  phones: PairedPhone[] = [],
  defaultBranches: Record<string, DefaultBranches> = {},
) {
  const conn = createFakeConnection({ ...structuredClone(fixtures), devices, localFiles, defaultBranches, phone: { phones } });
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
const rowOf = (project: string) => rows().find((row) => row?.startsWith(project))?.slice(project.length);
/** The projects a light still runs for. */
const waiting = () =>
  [...document.querySelectorAll(".send-row")].filter((row) => row.querySelector(".send-bar")).map((row) => row.querySelector(".send-name")!.textContent);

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
      "node_modules and target stay here.Never sent: shared (a link).",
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

  const NOTHING: LocalFiles = { files: [], folders: ["target"], left_out: [], only_there: [] };
  const KEY = { path: "app.key", bytes: 1024, state: "not_compared" as const, key: "a key or certificate" };
  const lines = () => [...document.querySelectorAll(".send-branch")].map((line) => line.textContent);
  const rest = () => document.querySelector(".send-rest")!.textContent;
  /** What CanvasAlert's row says. */
  async function canvas(local: Partial<LocalFiles>, here = SAME, there = SAME) {
    const page = await openPage(laptop(), { canvasalert: { ...NOTHING, ...local } }, [], { canvasalert: { here, there } });
    await openDevice("Laptop");
    await settle();
    return { ...page, row: () => rowOf("CanvasAlert") };
  }

  it("up_to_date_takes_main_and_every_local_file_to_be_the_same", async () => {
    const said = async (...args: Parameters<typeof canvas>) => {
      const { row } = await canvas(...args);
      const all = [row(), ...lines()];
      cleanup();
      return all;
    };
    expect(await said({})).toEqual(["Up to date"]);
    expect(await said({ only_there: ["a", "b"] })).toEqual(["2 files only on LaptopSend"]);
    expect(await said({ left_out: ["shared (a link)"] })).toEqual(["Nothing to send. Never sent: shared (a link)"]);
    expect(await said({ files: [KEY] })).toEqual(["Up to date · app.key not comparedSend"]);
    const same = "Local files are the same";
    const behind = branch({ type: "behind", commits: 591 });
    expect(await said({}, SAME, behind)).toEqual(["main is 591 commits behind GitHub on LaptopUpdate"]);
    expect(await said({}, behind, behind)).toEqual([
      "main is 591 commits behind GitHub on LaptopUpdate",
      "main is 591 commits behind GitHub on this PC",
    ]);
    expect(await said({ files: [KEY] }, SAME, behind)).toEqual([
      `${same} · app.key not comparedUpdate`,
      "main is 591 commits behind GitHub on Laptop",
    ]);
    expect(await said({}, branch({ type: "behind", commits: 1, held: "D:\\app has uncommitted changes" }))).toEqual([
      "main is 1 commit behind GitHub on this PC. It stays as it is: D:\\app has uncommitted changes",
    ]);
    expect(await said({}, branch({ type: "ahead", commits: 2 }))).toEqual(["main on this PC has 2 commits that are not on GitHub"]);
    expect(await said({}, SAME, branch({ type: "unchecked", why: "Update Feresa on Laptop first." }))).toEqual([
      "main on Laptop could not be compared with GitHub: Update Feresa on Laptop first",
    ]);
    const many = "Git leaves out 3000 files here, too many to compare.";
    expect(await said({ problem: many }, SAME, branch({ type: "behind", commits: 591 }))).toEqual([
      `${many}Update`,
      "main is 591 commits behind GitHub on Laptop",
    ]);
    const alone = branch({ type: "no_remote" });
    expect(await said({}, alone, alone)).toEqual(["Not on GitHub, so its commits were not compared"]);
  });

  it("nothing_is_up_to_date_before_main_was_compared", async () => {
    const { conn, press } = await openPage(laptop(), { canvasalert: NOTHING });
    const request = conn.request.bind(conn);
    conn.request = async (method, params) => {
      if (method === "device.default_branch") throw new RpcFailure("internal", "It went wrong.");
      return request(method, params);
    };
    await openDevice("Laptop");
    expect(rows()).toContain("CanvasAlertIt went wrong.");
    cleanup();
    const slow = await openPage(laptop(), { canvasalert: NOTHING });
    const ask = slow.conn.request.bind(slow.conn);
    conn.request = request;
    slow.conn.request = (method, params) => (method === "device.default_branch" ? new Promise(() => {}) : ask(method, params));
    await openDevice("Laptop");
    expect(rest()).toBe(`Comparing, 0 of ${fixtures.projects.length} done`);
    expect(waiting()).toEqual(fixtures.projects.map((project) => project.name));
  });

  it("files_do_not_wait_long_for_a_slow_github", async () => {
    const { conn } = await openPage();
    const request = conn.request.bind(conn);
    conn.request = (method, params) => (method === "device.default_branch" ? new Promise(() => {}) : request(method, params));
    await openDevice("Laptop");
    expect(waiting()).toContain("Feresa");
    await waitFor(() => expect(rowOf("Feresa")).toBe("2 files, 4 KB · 1 changed on bothSend"), { timeout: 10_000 });
    // Nothing says yet that these are the same.
    expect(waiting()).toEqual(fixtures.projects.map((project) => project.name).filter((name) => !["Feresa", "CanvasAlert"].includes(name)));
    expect(rest()).toMatch(/^Comparing, 1 of \d+ done$/);
  });

  it("each_project_says_how_it_stands_as_soon_as_it_is_known", async () => {
    const { conn } = await openPage();
    const request = conn.request.bind(conn);
    conn.request = (method, params) => {
      const slow = method === "device.local_files" && (params as { project_id: string }).project_id === "canvasalert";
      return slow ? new Promise(() => {}) : request(method, params);
    };
    await openDevice("Laptop");
    expect(rows()).toHaveLength(fixtures.projects.length + 1);
    expect(rowOf("Feresa")).toBe("2 files, 4 KB · 1 changed on bothSend");
    expect(waiting()).toEqual(["CanvasAlert"]);
  });

  it("opened_again_it_shows_what_it_last_found_and_claims_nothing_before_it_checked", async () => {
    const both = { canvasalert: { here: SAME, there: branch({ type: "behind", commits: 2 }) } };
    const { conn, view, press } = await openPage(laptop(), { feresa: LOCAL.feresa!, canvasalert: NOTHING }, [], both);
    await openDevice("Laptop");
    const other = fixtures.projects.find((project) => !["Feresa", "CanvasAlert"].includes(project.name))!.name;
    expect(rowOf(other)).toBe("Up to date");
    await press("Close");
    const request = conn.request.bind(conn);
    const held: (() => void)[] = [];
    conn.request = async (method, params) => {
      if (method === "device.local_files" || method === "device.default_branch") await new Promise<void>((done) => held.push(done));
      return request(method, params);
    };
    await openDevice("Laptop");
    expect(waiting()).toEqual([]);
    expect(rest()).toBe("Checking again…");
    expect(rowOf(other)).toBe("Up to date when last checked");
    const button = (name: string) => view.getByRole<HTMLButtonElement>("button", { name });
    expect(rowOf("Feresa")).toBe("2 files, 4 KB · 1 changed on bothSend");
    expect(button("Send Feresa's files").disabled).toBe(true);
    expect(button("Update CanvasAlert").disabled).toBe(true);
    await waitFor(() => {
      for (const go of held.splice(0)) go();
      expect(rest()).toBe(`${fixtures.projects.length - 2} project${fixtures.projects.length === 3 ? "" : "s"} up to date`);
    });
    expect(rowOf(other)).toBe("Up to date");
    expect(button("Send Feresa's files").disabled).toBe(false);
    expect(button("Update CanvasAlert").disabled).toBe(false);
  });

  /** Opens the box once, closes it, and opens it again with `answer` in the way of what it asks. */
  async function again(page: Awaited<ReturnType<typeof openPage>>, answer: (method: string, project: string) => Promise<unknown> | undefined) {
    await openDevice("Laptop");
    await settle();
    await page.press("Close");
    const request = page.conn.request.bind(page.conn);
    page.conn.request = (method, params) =>
      (answer(method, (params as { project_id?: string }).project_id ?? "") as ReturnType<typeof request> | undefined) ?? request(method, params);
    await openDevice("Laptop");
    await settle();
  }

  it("a_check_that_failed_does_not_take_the_place_of_what_was_known", async () => {
    const page = await openPage();
    const failed = { ...NOTHING, problem: "Laptop did not answer." };
    let isAway = true;
    await again(page, (method) => (isAway && method === "device.local_files" ? Promise.resolve(failed) : undefined));
    expect(rowOf("Feresa")).toBe("Laptop did not answer.");
    await page.press("Close");
    isAway = false;
    const request = page.conn.request.bind(page.conn);
    page.conn.request = (method, params) => (method.startsWith("device.") ? new Promise(() => {}) : request(method, params));
    await openDevice("Laptop");
    expect(rowOf("Feresa")).toBe("2 files, 4 KB · 1 changed on bothSend");
    expect(rest()).toBe("Checking again…");
  });

  it("a_project_that_cannot_be_compared_is_known_when_opened_again", async () => {
    const problem = "Git does not track this project.";
    const page = await openPage(laptop(), { canvasalert: { ...NOTHING, problem } });
    await again(page, (method) => (method.startsWith("device.") ? new Promise(() => {}) : undefined));
    expect(rowOf("CanvasAlert")).toBe(problem);
    expect(rest()).toBe("Checking again…");
  });

  it("an_old_answer_about_main_does_not_hold_the_files_back", async () => {
    const files = [{ path: ".env", bytes: 1024, state: "new" as const }];
    const both = { canvasalert: { here: SAME, there: branch({ type: "behind", commits: 591 }) } };
    const page = await openPage(laptop(), { canvasalert: { ...NOTHING, files } }, [], both);
    await again(page, (method) => (method === "device.default_branch" ? new Promise(() => {}) : undefined));
    expect(page.view.getByRole<HTMLButtonElement>("button", { name: "Update CanvasAlert" }).disabled).toBe(true);
    await waitFor(() => page.view.getByRole("button", { name: "Send CanvasAlert's files" }), { timeout: 10_000 });
    await page.press("Send CanvasAlert's files");
    expect(page.sent()).toMatchObject([{ files: [{ path: ".env" }] }]);
  });

  it("one_button_updates_main_and_sends_the_ticked_files", async () => {
    const files = [{ path: ".env", bytes: 1024, state: "new" as const }];
    const { conn, press, sent, row } = await canvas({ files }, SAME, branch({ type: "behind", commits: 591 }));
    expect(row()).toBe("1 file, 1 KBUpdate");
    await press("Update CanvasAlert");
    const asked = called(conn, "device.default_branch").map((call) => call.params);
    expect(asked.at(-1)).toEqual({ device_id: LAPTOP, project_id: "canvasalert", update: true });
    expect(sent()).toEqual([{ device_id: LAPTOP, to: { type: "project", project_id: "canvasalert" }, files: [{ path: ".env" }] }]);
    await waitFor(() => expect(row()).toBe("Up to date"), { timeout: 10_000 });
    expect(rest()).toBe(`${fixtures.projects.length} projects up to date`);
    expect(lines()).toEqual([]);
  });

  it("a_key_is_compared_once_picked_and_goes_only_when_ticked", async () => {
    const { conn, view, press, sent, row } = await canvas({ files: [KEY, { ...KEY, path: "b.key", state: "newer", there: "old" }] });
    expect(row()).toBe("Nothing ticked · app.key not comparedSend");
    await press(/^CanvasAlert/);
    const box = (name: RegExp) => view.getByRole("checkbox", { name });
    expect(box(/b\.key/).getAttribute("aria-checked")).toBe("false");
    expect(box(/app\.key/).textContent).toContain("Not compared, a key or certificate");
    fireEvent.click(box(/app\.key/));
    await settle();
    await settle();
    expect(called(conn, "device.local_files").at(-1)!.params).toMatchObject({ project_id: "canvasalert", pick: "app.key" });
    expect(box(/app\.key/).getAttribute("aria-checked")).toBe("true");
    await press("Send CanvasAlert's files");
    expect(sent()).toMatchObject([{ files: [{ path: "app.key" }] }]);
  });

  it("updating_one_project_holds_the_others_back", async () => {
    const behind = { here: SAME, there: branch({ type: "behind", commits: 2 }) };
    const both = { feresa: behind, canvasalert: behind };
    const { conn, view, press, sent } = await openPage(laptop(), { feresa: LOCAL.feresa!, canvasalert: NOTHING }, [], both);
    await openDevice("Laptop");
    await settle();
    const request = conn.request.bind(conn);
    let answer = () => {};
    conn.request = async (method, params) => {
      if (method === "device.default_branch") await new Promise<void>((done) => (answer = done));
      return request(method, params);
    };
    expect(rest()).toBe("1 project up to date");
    await press("Update CanvasAlert");
    const other = () => view.getByRole<HTMLButtonElement>("button", { name: "Update Feresa" });
    expect(other().disabled).toBe(true);
    answer();
    await waitFor(() => expect(other().disabled).toBe(false));
    expect(rest()).toBe("2 projects up to date");
    expect(sent()).toEqual([]);
  });

  it("two_keys_picked_in_a_row_are_both_ticked", async () => {
    const { view, press } = await canvas({ files: [KEY, { ...KEY, path: "b.key" }] });
    await press(/^CanvasAlert/);
    const box = (name: RegExp) => view.getByRole("checkbox", { name });
    fireEvent.click(box(/app\.key/));
    expect(box(/app\.key/).textContent).toContain("Comparing…");
    fireEvent.click(box(/b\.key/));
    for (const name of [/app\.key/, /b\.key/]) await waitFor(() => expect(box(name).getAttribute("aria-checked")).toBe("true"));
  });

  it("a_key_an_older_feresa_refuses_cannot_be_ticked", async () => {
    const { view, press, row } = await canvas({ files: [{ ...KEY, state: "refused" }] });
    expect(row()).toBe("Up to date · app.key not comparedSend");
    await press(/^CanvasAlert/);
    const key = view.getByRole<HTMLButtonElement>("checkbox", { name: /app\.key/ });
    expect(key.disabled).toBe(true);
    expect(key.textContent).toContain("Update Feresa on Laptop to send it");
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
