import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import type { AppInstall } from "../protocol/AppInstall";

// The chat has its own tests.
vi.mock("../chat/ChatView", () => ({ ChatView: () => document.createElement("div") }));

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
const command = (name: string) => ({ name, description: `What ${name} does` });
const file = (name: string) => ({ name, folder: false, copyable: true, size: 12 });
const folder = (name: string, copyable = true) => ({ name, folder: true, copyable });

const seed = {
  ...fixtures,
  commands: { feresa: [command("efficient"), command("running-a-slice"), command("ship")] },
  untracked: {
    feresa: {
      "": [folder("config", false), folder("certs"), file(".env"), file("CLAUDE.md")],
      config: [file("local.json")],
    },
  },
};

async function open(project = "Feresa", projects = seed.projects, namedInstalls?: Record<string, AppInstall>) {
  const conn = createFakeConnection({ ...seed, projects, namedInstalls });
  const view = render(() => (
    <ConnectionContext.Provider value={conn}>
      <App />
    </ConnectionContext.Provider>
  ));
  await settle();
  const show = async () => {
    fireEvent.click(view.getByRole("button", { name: `More for ${project}` }));
    fireEvent.click(view.getByRole("menuitem", { name: "Start settings" }));
    await settle();
    return within(view.getByRole("dialog", { name: `Start settings for ${project}` }));
  };
  const saved = () => conn.calls.filter((c) => c.method === "project.set_start_settings").map((c) => c.params);
  return { view, dialog: await show(), show, saved };
}

const names = (dialog: ReturnType<typeof within>) =>
  within(dialog.getByRole("list", { name: "Copy into new worktrees" }))
    .getAllByRole("listitem")
    .map((row) => row.textContent);

beforeEach(() => localStorage.clear());
afterEach(cleanup);

describe("start settings", () => {
  it("keeps_the_picked_skill_and_files", async () => {
    const { view, dialog, show, saved } = await open();
    expect(names(dialog)).toEqual(["CLAUDE.md", "CLAUDE.local.md", ".claude"]);
    fireEvent.click(dialog.getByRole("button", { name: "Skill to start issues with /efficient" }));
    const filter = dialog.getByRole("combobox", { name: "Filter skills" });
    fireEvent.input(filter, { target: { value: "/slice" } });
    expect(dialog.getAllByRole("option").map((row) => row.querySelector("code")?.textContent)).toEqual(["/running-a-slice"]);
    fireEvent.keyDown(filter, { key: "Enter" });
    dialog.getByRole("button", { name: "Skill to start issues with /running-a-slice" });
    fireEvent.click(dialog.getByRole("button", { name: "Remove CLAUDE.local.md" }));
    fireEvent.click(dialog.getByRole("button", { name: "Save" }));
    await settle();
    expect(saved()).toEqual([{ project_id: "feresa", skill: "running-a-slice", files: ["CLAUDE.md", ".claude/"] }]);
    expect(view.queryByRole("dialog")).toBeNull();

    const again = await show();
    expect(names(again)).toEqual(["CLAUDE.md", ".claude"]);
    fireEvent.click(again.getByRole("button", { name: "Skill to start issues with /running-a-slice" }));
    fireEvent.click(again.getByRole("option", { name: /^None/ }));
    fireEvent.click(again.getByRole("button", { name: "Save" }));
    await settle();
    expect(saved()[1]).toEqual({ project_id: "feresa", files: ["CLAUDE.md", ".claude/"] });
  });

  it("keeps_the_command_for_after_a_merge_and_clears_it", async () => {
    const { dialog, show, saved } = await open();
    const field = (of: typeof dialog) => of.getByRole("textbox", { name: "Run after a merge" }) as HTMLTextAreaElement;
    expect(field(dialog).value).toBe("");
    fireEvent.input(field(dialog), { target: { value: "git fetch\nnpm run deploy\n" } });
    fireEvent.click(dialog.getByRole("button", { name: "Save" }));
    await settle();
    expect(saved()[0]).toMatchObject({ after_merge: "git fetch\nnpm run deploy" });

    const again = await show();
    expect(field(again).value).toBe("git fetch\nnpm run deploy");
    fireEvent.input(field(again), { target: { value: " " } });
    fireEvent.click(again.getByRole("button", { name: "Save" }));
    await settle();
    expect(saved()[1]).toMatchObject({ after_merge: "" });
    expect(field(await show()).value).toBe("");
  });

  it("keeps_what_the_command_does_for_the_bar", async () => {
    const { dialog, show, saved } = await open();
    const about = (of: typeof dialog) => of.queryByRole("textbox", { name: "What it does" }) as HTMLInputElement | null;
    expect(about(dialog)).toBeNull();
    fireEvent.input(dialog.getByRole("textbox", { name: "Run after a merge" }), { target: { value: "npm run deploy" } });
    fireEvent.input(about(dialog)!, { target: { value: "Puts it online " } });
    fireEvent.click(dialog.getByRole("button", { name: "Save" }));
    await settle();
    expect(saved()[0]).toMatchObject({ after_merge: "npm run deploy", after_merge_about: "Puts it online" });
    expect(about(await show())!.value).toBe("Puts it online");
  });

  it("keeps_how_the_iphone_app_is_installed_and_clears_it", async () => {
    const { dialog, show, saved } = await open();
    const field = (of: typeof dialog) =>
      of.getByRole("textbox", { name: "Install the iPhone app after a merge" }) as HTMLTextAreaElement;
    const paths = (of: typeof dialog) => of.queryByRole("textbox", { name: "What the app is built from" }) as HTMLTextAreaElement;
    const save = async (of: typeof dialog) => {
      fireEvent.click(of.getByRole("button", { name: "Save" }));
      await settle();
    };
    expect(field(dialog).value).toBe("");
    expect(paths(dialog)).toBeNull();
    fireEvent.input(field(dialog), { target: { value: "python scripts/mac.py phone\n" } });
    fireEvent.input(paths(dialog), { target: { value: "ios, crates\\phone\n\nios\n" } });
    await save(dialog);
    const install = { command: "python scripts/mac.py phone", paths: ["ios", "crates/phone"] };
    expect(saved()[0]).toMatchObject({ app_install: install });

    const again = await show();
    expect(field(again).value).toBe(install.command);
    expect(paths(again).value).toBe("ios\ncrates/phone");
    await save(again);
    expect(saved()[1]).not.toHaveProperty("app_install.command");

    const fewer = await show();
    fireEvent.input(paths(fewer), { target: { value: "" } });
    await save(fewer);
    expect(saved()[2]).toMatchObject({ app_install: { command: install.command, paths: [] } });

    const last = await show();
    fireEvent.input(field(last), { target: { value: " " } });
    await save(last);
    expect(saved()[3]).toMatchObject({ app_install: { command: "", paths: [] } });
    expect(field(await show()).value).toBe("");
  });

  it("shows_the_install_found_in_the_code_which_stays_found_until_it_is_changed_or_cleared", async () => {
    const found = { command: "python scripts/mac.py phone", paths: ["ios", "Core"] };
    const { dialog, show, saved } = await open("Feresa", seed.projects, { feresa: found });
    const field = (of: typeof dialog) =>
      of.getByRole("textbox", { name: "Install the iPhone app after a merge" }) as HTMLTextAreaElement;
    const hint = (of: typeof dialog) => of.queryByText(/Found in scripts\/mac\.py/);
    const save = async (of: typeof dialog) => {
      fireEvent.click(of.getByRole("button", { name: "Save" }));
      await settle();
    };
    expect(field(dialog).value).toBe(found.command);
    expect((dialog.getByRole("textbox", { name: "What the app is built from" }) as HTMLTextAreaElement).value).toBe("ios\nCore");
    expect(hint(dialog)).not.toBeNull();
    await save(dialog);
    expect((saved()[0] as { app_install?: AppInstall }).app_install).toBeUndefined();

    const again = await show();
    expect(hint(again)).not.toBeNull();
    fireEvent.input(field(again), { target: { value: "" } });
    expect(hint(again)).toBeNull();
    await save(again);
    expect(saved()[1]).toMatchObject({ app_install: { command: "", paths: [] } });

    const off = await show();
    expect(field(off).value).toBe("");
    expect(hint(off)).toBeNull();
    await save(off);
    expect(field(await show()).value).toBe("");
  });

  it("a_folder_without_git_has_only_the_skill_and_keeps_its_files", async () => {
    const plain = seed.projects.map((p) => (p.id === "feresa" ? { ...p, is_git: false } : p));
    const { dialog, saved } = await open("Feresa", plain);
    expect(dialog.queryByText("Copy into new worktrees")).toBeNull();
    expect(dialog.queryByRole("button", { name: "Add files" })).toBeNull();
    expect(dialog.queryByRole("textbox")).toBeNull();
    fireEvent.click(dialog.getByRole("button", { name: "Skill to start issues with /efficient" }));
    fireEvent.click(dialog.getByRole("option", { name: /^\/ship/ }));
    fireEvent.click(dialog.getByRole("button", { name: "Save" }));
    await settle();
    expect(saved()).toEqual([
      { project_id: "feresa", skill: "ship", files: ["CLAUDE.md", "CLAUDE.local.md", ".claude/"] },
    ]);
  });

  it("escape_closes_the_skill_list_before_the_dialog", async () => {
    const { view, dialog } = await open();
    fireEvent.click(dialog.getByRole("button", { name: /^Skill to start/ }));
    fireEvent.keyDown(dialog.getByRole("combobox"), { key: "Escape" });
    expect(dialog.queryByRole("listbox")).toBeNull();
    const field = dialog.getByRole("button", { name: /^Skill to start/ });
    expect(document.activeElement).toBe(field);
    fireEvent.keyDown(field, { key: "Escape" });
    expect(view.queryByRole("dialog")).toBeNull();
  });

  it("adds_only_files_git_does_not_track_from_inside_the_project", async () => {
    const { view, dialog, saved } = await open();
    fireEvent.click(dialog.getByRole("button", { name: "Add files" }));
    await settle();
    await settle();
    const picker = within(view.getByRole("dialog", { name: "Files in Feresa that git does not track" }));
    const row = (name: string) => picker.getByRole("option", { name: new RegExp(name.replace(".", "\\.")) });
    const tick = (name: string) => fireEvent.click(row(name).querySelector(".disk-tick")!);
    expect(picker.queryByRole("navigation", { name: "Places" })).toBeNull();
    const up = picker.getByRole("button", { name: "Up one folder" }) as HTMLButtonElement;
    expect(up.disabled).toBe(true);
    tick("certs");
    tick(".env");
    tick("CLAUDE.md");
    // A folder git tracks is only a way in: its tick box is none, so the click opens it.
    expect(row("config").querySelector(".disk-tick")!.hasAttribute("data-none")).toBe(true);
    tick("config");
    await settle();
    expect(up.disabled).toBe(false);
    tick("local.json");
    fireEvent.click(picker.getByRole("button", { name: "Add 4" }));
    await settle();
    const all = ["CLAUDE.md", "CLAUDE.local.md", ".claude", "certs", ".env", "config/local.json"];
    expect(names(dialog)).toEqual(all);
    fireEvent.click(dialog.getByRole("button", { name: "Save" }));
    await settle();
    expect(saved()).toEqual([
      {
        project_id: "feresa",
        skill: "efficient",
        files: ["CLAUDE.md", "CLAUDE.local.md", ".claude/", "certs/", ".env", "config/local.json"],
      },
    ]);
  });
});
