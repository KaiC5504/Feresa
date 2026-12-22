import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createFakeDisk } from "../dev/fakeDisk";
import type { Project } from "../protocol/Project";
import type { DiskListing, PickKind } from "../shell/host";
import { somethingOpen } from "../state/idle";
import { FilePicker } from "./FilePicker";

const project = (name: string, path: string, created_ms: number) =>
  ({ id: name, name, path, is_git: true, position: 0, collapsed: false, created_ms }) as Project;
const PROJECTS = [project("Sona", String.raw`D:\Repos\Apps\Sona`, 2), project("Me", String.raw`C:\Users\me`, 1)];
const DOWNLOADS = String.raw`C:\Users\me\Downloads`;

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

async function show(kind: PickKind, disk = createFakeDisk()) {
  const answer = vi.fn();
  const view = render(() => <FilePicker disk={disk} request={{ kind, answer }} projects={PROJECTS} />);
  await settle();
  await settle();
  const dialog = view.getByRole("dialog");
  const inside = within(dialog);
  return {
    disk,
    answer,
    view,
    dialog,
    inside,
    filter: () => inside.getByRole("combobox") as HTMLInputElement,
    place: (name: string) => within(inside.getByRole("navigation", { name: "Places" })).getByRole("button", { name }),
    row: (name: string | RegExp) => inside.getByRole("option", { name }),
    names: () => inside.queryAllByRole("option").map((row) => row.querySelector(".disk-name")!.textContent),
    active: () => dialog.querySelector("[data-active] .disk-name")?.textContent,
    at: () => [...dialog.querySelectorAll(".disk-crumb")].map((c) => c.textContent).join("\\"),
    tick: (name: string | RegExp) => fireEvent.click(inside.getByRole("option", { name }).querySelector(".disk-tick")!),
    async click(target: Element, init: MouseEventInit = {}) {
      fireEvent.click(target, init);
      await settle();
    },
    async key(key: string, init: KeyboardEventInit = {}) {
      fireEvent.keyDown(document.activeElement!, { key, ...init });
      await settle();
    },
  };
}

beforeEach(() => localStorage.clear());
afterEach(cleanup);

describe("attaching", () => {
  it("opens_in_downloads_newest_first_with_the_filter_ready", async () => {
    const p = await show("files");
    expect(p.at()).toBe(DOWNLOADS);
    expect(p.names().slice(0, 3)).toEqual(["Fonts", "export mock-up.png", "colours.svg"]);
    expect(document.activeElement).toBe(p.filter());
    expect((p.inside.getByRole("button", { name: "Attach" }) as HTMLButtonElement).disabled).toBe(true);
    expect(somethingOpen()).toBe(true);
  });

  it("ticks_stay_across_folders_and_folders_can_be_ticked", async () => {
    const p = await show("files");
    await p.click(p.row(/export mock-up/));
    p.tick(/Fonts/);
    expect(p.at()).toBe(DOWNLOADS);
    await p.click(p.place("Documents"));
    await p.click(p.row(/Plan 2027/));
    await p.click(p.inside.getByRole("button", { name: "Attach 3" }));
    const paths = [String.raw`${DOWNLOADS}\export mock-up.png`, String.raw`${DOWNLOADS}\Fonts`, String.raw`C:\Users\me\Documents\Plan 2027.docx`];
    expect(p.disk.finished).toEqual([paths]);
    expect(p.answer).toHaveBeenCalledExactlyOnceWith(paths);
  });

  it("opens_where_the_last_files_came_from_or_downloads_when_that_is_gone", async () => {
    const first = await show("files");
    await first.click(first.place("Documents"));
    await first.click(first.row(/Budget/));
    await first.click(first.inside.getByRole("button", { name: "Attach" }));
    cleanup();
    const second = await show("files");
    expect(second.at()).toBe(String.raw`C:\Users\me\Documents`);
    cleanup();
    localStorage.setItem("feresa.picker.folder", String.raw`F:\gone`);
    const third = await show("files");
    expect(third.at()).toBe(DOWNLOADS);
    expect(third.inside.queryByRole("alert")).toBeNull();
  });

  it("a_refused_pick_says_why_and_stays_open", async () => {
    const disk = createFakeDisk();
    disk.finishPicker = () => Promise.reject(new Error("Feresa takes only what its picker showed."));
    const p = await show("files", disk);
    await p.click(p.row(/brief/));
    await p.click(p.inside.getByRole("button", { name: "Attach" }));
    expect(p.inside.getByRole("alert").textContent).toBe("Feresa takes only what its picker showed.");
    expect(p.answer).not.toHaveBeenCalled();
    expect((p.inside.getByRole("button", { name: "Attach" }) as HTMLButtonElement).disabled).toBe(false);
  });
});

describe("a project folder", () => {
  it("opens_beside_the_newest_project_and_adds_the_folder_shown", async () => {
    const p = await show("folder");
    expect(p.at()).toBe(String.raw`D:\Repos\Apps`);
    expect(p.dialog.querySelector(".disk-tick")).toBeNull();
    await p.click(p.row(/README/));
    expect(p.at()).toBe(String.raw`D:\Repos\Apps`);
    await p.click(p.row(/Atlas/));
    await p.click(p.inside.getByRole("button", { name: "Add Atlas" }));
    expect(p.answer).toHaveBeenCalledExactlyOnceWith([String.raw`D:\Repos\Apps\Atlas`]);
  });

  it("a_whole_drive_is_not_a_project", async () => {
    const p = await show("folder");
    await p.click(p.place("C:"));
    expect((p.inside.getByRole("button", { name: "Add C:" }) as HTMLButtonElement).disabled).toBe(true);
    await p.key("Enter", { ctrlKey: true });
    expect(p.answer).not.toHaveBeenCalled();
  });
});

describe("nothing blinks", () => {
  it("a_tick_changes_its_row_and_the_footer_alone", async () => {
    const p = await show("files");
    const seen: MutationRecord[] = [];
    const watch = new MutationObserver((records) => seen.push(...records));
    watch.observe(document.body, { subtree: true, childList: true, attributes: true });
    const row = p.row(/export mock-up/);
    const before = p.active();
    await p.click(row);
    seen.push(...watch.takeRecords());
    watch.disconnect();
    const foot = p.dialog.querySelector(".disk-foot")!;
    const rows = [...p.dialog.querySelectorAll(".disk-row")];
    // The row that was active hands its mark over, and the filter names the new one.
    const old = rows.find((r) => r.querySelector(".disk-name")!.textContent === before)!;
    const allowed = [row, old, foot, p.filter()];
    expect(seen.length).toBeGreaterThan(0);
    expect(seen.filter((m) => !allowed.some((part) => part.contains(m.target)))).toEqual([]);
  });

  it("the_dialog_places_and_kept_rows_live_through_filtering_sorting_and_opening_a_folder", async () => {
    const p = await show("files");
    const scrim = document.querySelector(".dialog-scrim");
    const place = p.place("Downloads");
    const row = p.row(/brief/);
    fireEvent.input(p.filter(), { target: { value: "brief" } });
    expect(p.names()).toEqual(["brief.pdf"]);
    expect(p.row(/brief/)).toBe(row);
    fireEvent.input(p.filter(), { target: { value: "" } });
    await p.click(p.inside.getByRole("button", { name: "Sort by size" }));
    expect(p.names()[1]).toBe("demo.mp4");
    expect(p.row(/brief/)).toBe(row);
    await p.click(p.row(/Fonts/));
    expect(p.view.getByRole("dialog")).toBe(p.dialog);
    expect(document.querySelector(".dialog-scrim")).toBe(scrim);
    expect(p.place("Downloads")).toBe(place);
  });

  it("the_old_list_stays_until_the_new_one_is_ready_and_a_later_click_wins", async () => {
    const disk = createFakeDisk();
    const read = disk.listFolder;
    const held: (() => void)[] = [];
    let slow = false;
    disk.listFolder = async (id, path) => {
      const found: DiskListing = await read(id, path);
      if (slow && path.endsWith("Documents")) await new Promise<void>((resolve) => held.push(resolve));
      return found;
    };
    const p = await show("files", disk);
    slow = true;
    const before = p.names();
    await p.click(p.place("Documents"));
    expect(p.names()).toEqual(before);
    await p.click(p.place("Desktop"));
    expect(p.names()).toEqual(["notes.txt"]);
    held.forEach((go) => go());
    await settle();
    expect(p.names()).toEqual(["notes.txt"]);
  });

  it("a_folder_of_thousands_draws_only_what_shows", async () => {
    const p = await show("files");
    await p.click(p.place("D:"));
    await p.click(p.row(/Many files/));
    expect(p.names().length).toBeLessThan(50);
    const list = p.dialog.querySelector(".disk-list")!;
    list.scrollTop = 34 * 4000;
    fireEvent.scroll(list);
    expect(p.names()).toContain("file 4001.txt");
    expect(p.names().length).toBeLessThan(50);
  });
});

describe("getting around", () => {
  it("the_second_click_of_a_double_click_does_nothing", async () => {
    const p = await show("files");
    await p.click(p.place("Documents"));
    await p.click(p.row(/Invoices/), { detail: 1 });
    await p.click(p.place("Documents"));
    await p.click(p.row(/Budget/), { detail: 1 });
    await p.click(p.row(/Budget/), { detail: 2 });
    p.inside.getByRole("button", { name: "Attach" });
    expect(p.row(/Budget/).getAttribute("aria-selected")).toBe("true");
  });

  it("a_press_on_the_dimmed_page_closes_it_but_not_the_double_click_that_opened_it", async () => {
    const now = vi.spyOn(performance, "now").mockReturnValue(1000);
    const p = await show("files");
    const scrim = document.querySelector(".dialog-scrim")!;
    fireEvent.pointerDown(scrim);
    expect(p.answer).not.toHaveBeenCalled();
    now.mockReturnValue(1600);
    fireEvent.pointerDown(scrim);
    expect(p.answer).toHaveBeenCalledExactlyOnceWith([]);
    now.mockRestore();
  });

  it("the_keyboard_moves_opens_ticks_and_goes_up", async () => {
    const p = await show("files");
    expect(p.active()).toBe("Fonts");
    await p.key("ArrowDown");
    await p.key(" ");
    expect(p.row(/export mock-up/).getAttribute("aria-selected")).toBe("true");
    await p.key("Backspace");
    expect(p.at()).toBe(String.raw`C:\Users\me`);
    expect(p.active()).toBe("Downloads");
    await p.key("Enter");
    expect(p.at()).toBe(DOWNLOADS);
    await p.key("Enter", { ctrlKey: true });
    expect(p.answer).toHaveBeenCalledExactlyOnceWith([String.raw`${DOWNLOADS}\export mock-up.png`]);
  });

  it("a_space_inside_a_filter_is_typed", async () => {
    const p = await show("files");
    fireEvent.input(p.filter(), { target: { value: "export" } });
    expect(fireEvent.keyDown(p.filter(), { key: " " })).toBe(true);
    expect(p.row(/export/).getAttribute("aria-selected")).toBe("false");
    // Backspace edits the filter while there is one.
    expect(fireEvent.keyDown(p.filter(), { key: "Backspace" })).toBe(true);
    expect(p.at()).toBe(DOWNLOADS);
  });

  it("a_typed_file_opens_its_folder_with_the_file_ticked", async () => {
    const p = await show("files");
    fireEvent.click(p.dialog.querySelector(".disk-path")!);
    await settle();
    const typed = p.inside.getByRole("textbox", { name: "Path" }) as HTMLInputElement;
    expect(document.activeElement).toBe(typed);
    expect(typed.value).toBe(DOWNLOADS);
    typed.value = '"c:/users/me/documents/budget.xlsx"';
    await p.key("Enter");
    expect(p.at()).toBe(String.raw`C:\Users\me\Documents`);
    expect(p.row(/Budget/).getAttribute("aria-selected")).toBe("true");
    expect(p.active()).toBe("Budget.xlsx");
  });

  it("a_typed_path_that_fails_says_why_and_escape_goes_back", async () => {
    const p = await show("files");
    fireEvent.click(p.dialog.querySelector(".disk-path")!);
    await settle();
    const typed = p.inside.getByRole("textbox", { name: "Path" }) as HTMLInputElement;
    typed.value = String.raw`D:\nope`;
    await p.key("Enter");
    expect(p.inside.getByRole("alert").textContent).toMatch(/^D:\\nope could not be opened/);
    expect(typed.value).toBe(String.raw`D:\nope`);
    await p.key("Escape");
    expect(p.answer).not.toHaveBeenCalled();
    expect(p.at()).toBe(DOWNLOADS);
    expect(p.names()).toContain("brief.pdf");
    await p.key("Escape");
    expect(p.answer).toHaveBeenCalledExactlyOnceWith([]);
  });

  it("closing_tells_the_shell", async () => {
    const p = await show("files");
    p.view.unmount();
    expect(p.disk.closed).toEqual([1]);
  });
});
