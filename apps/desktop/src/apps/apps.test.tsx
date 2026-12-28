import { cleanup, fireEvent, render, waitFor, within } from "@solidjs/testing-library";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { App } from "../App";
import { createFakeBrowser } from "../browser/fake";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import type { AppProgram } from "../protocol/AppProgram";
import type { AppTask } from "../protocol/AppTask";
import type { PageAnswer } from "../protocol/PageAnswer";
import type { Thread } from "../protocol/Thread";
import { keyOf } from "./keys";
import { APPS } from "./kinds";
import type { AppAct, AppEnd, AppProject, AppsShell, AppStart, AppWindow } from "./shell";

vi.mock("../chat/ChatView", () => ({ ChatView: () => document.createElement("section") }));

const SESSION = "issue-view";
const THREAD = "issue-view-claude";
const GODOT = String.raw`D:\Tools\Godot_v4.7.exe`;
const GAME: AppWindow = { id: "11", app: "godot", session: SESSION, title: "Rain (DEBUG)", program: GODOT };
const EDITOR: AppWindow = { ...GAME, id: "12", title: "main.tscn - Rain - Godot Engine" };

async function show(tabs: object = {}, { knows = true, projects = [{ folder: "C:\\rain", name: "Rain" }] as AppProject[], opens = [GAME] as AppWindow[] } = {}) {
  localStorage.setItem("feresa.session", SESSION);
  if (knows) localStorage.setItem("feresa.apps", JSON.stringify({ godot: GODOT }));
  localStorage.setItem("feresa.tabs", JSON.stringify({ [SESSION]: { front: `chat:${THREAD}`, closed: [], diffs: [], pages: [], ...tabs } }));
  const conn = createFakeConnection(structuredClone(fixtures));
  const asked = vi.spyOn(conn, "request");
  let tell: (windows: AppWindow[]) => void = () => {};
  let end: (end: AppEnd) => void = () => {};
  const acts: AppAct[] = [];
  const shell = {
    follow: vi.fn(async () => {}),
    projects: vi.fn(async () => projects),
    exists: vi.fn(async () => true),
    start: vi.fn(async (_: AppStart) => {
      setTimeout(() => tell(opens), 0);
      return 7;
    }),
    show: vi.fn(async (_id: string | null, ..._where: unknown[]) => false),
    focus: vi.fn(async () => {}),
    look: vi.fn(async () => ({ src: "data:image/jpeg;base64,PIC", width: 1000, height: 500, full: { width: 2000, height: 1000 } })),
    act: vi.fn(async (_: string, act: AppAct) => void acts.push(act)),
    said: vi.fn(async () => "score 3\n"),
    close: vi.fn(async () => {}),
    stop: vi.fn(async () => {}),
    leave: vi.fn(async () => {}),
    onWindows: (handler: typeof tell) => ((tell = handler), () => {}),
    onEnded: (handler: typeof end) => ((end = handler), () => {}),
  } satisfies AppsShell;
  const view = render(() => (
    <ConnectionContext.Provider value={conn}>
      <App browser={createFakeBrowser()} apps={shell} />
    </ConnectionContext.Provider>
  ));
  await view.findByRole("tablist");
  await new Promise((done) => setTimeout(done, 0));
  let id = 0;
  return {
    ...view,
    shell,
    acts,
    tell: (...windows: AppWindow[]) => tell(windows),
    end: (more: Partial<AppEnd> = {}) => end({ session: SESSION, run: 7, code: 1, said: "It broke.", ...more }),
    ask(task: AppTask) {
      const mine = ++id;
      conn.emit("app.asked", { id: mine, thread_id: THREAD, session_id: SESSION, task });
      return waitFor(
        () => {
          const call = asked.mock.calls.find(([method, params]) => method === "browser.answer" && (params as { id: number }).id === mine);
          if (call === undefined) throw new Error("no answer");
          return (call[1] as { answer: PageAnswer }).answer;
        },
        { timeout: 4_000 },
      );
    },
    programs: (...programs: AppProgram[]) => conn.emit("app.programs", { programs }),
    ends: async (change: Partial<Thread> = {}) => {
      const thread = (await conn.request("thread.list", { session_id: SESSION })).find(({ id }) => id === THREAD)!;
      conn.emit("thread.changed", { ...thread, status: "idle", ...change });
    },
    tab: () => view.queryAllByRole("tab").find((tab) => /Rain|Godot/.test(tab.textContent ?? "")),
    front: () => view.getAllByRole("tab").find((tab) => tab.getAttribute("aria-selected") === "true")?.textContent,
  };
}

const open: AppTask = { tool: "open", app: "godot", editor: false, args: [] };
const command = { thread: THREAD, what: "Take pictures of the game" };

beforeEach(() => {
  localStorage.clear();
  window.innerWidth = 1440;
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("claude_opens_the_project_behind_the_chat_and_its_unseen_tab_goes_with_the_turn", async () => {
  const app = await show();
  const front = app.front();
  const answer = await app.ask(open);
  expect(answer.text).toContain("Rain is open.");
  expect(answer.text).toContain("score 3");
  expect(answer.image).toEqual({ media_type: "image/jpeg", data_base64: "PIC" });
  expect(app.shell.start).toHaveBeenCalledWith(expect.objectContaining({ session: SESSION, program: GODOT, folder: "C:\\rain", editor: false }));
  expect(app.front()).toBe(front);
  expect(app.tab()!.querySelector(".claude-mark")).not.toBeNull();
  expect(app.shell.show).not.toHaveBeenCalledWith("11", expect.anything(), expect.anything());
  await app.ends();
  await waitFor(() => expect(app.tab()).toBeUndefined());
  expect(app.shell.leave).toHaveBeenCalledWith(SESSION);
});

it("a_tab_the_owner_looked_at_stays_after_the_turn", async () => {
  const app = await show();
  await app.ask(open);
  fireEvent.click(app.tab()!);
  await waitFor(() => expect(app.shell.show).toHaveBeenCalledWith("11", expect.anything(), expect.anything()));
  await app.ends();
  await new Promise((done) => setTimeout(done, 50));
  expect(app.tab()).toBeDefined();
  expect(app.shell.leave).not.toHaveBeenCalled();
});

it("claude_acts_at_places_of_the_picture_in_the_windows_own_pixels", async () => {
  const app = await show();
  await app.ask(open);
  expect((await app.ask({ tool: "act", action: "click", at: "100,50" })).text).toContain("Clicked 100,50.");
  await app.ask({ tool: "act", action: "drag", at: "0,0", to: "1000,500" });
  await app.ask({ tool: "act", action: "press", text: "Ctrl+S" });
  await app.ask({ tool: "act", action: "scroll", at: "10,10", text: "down 2" });
  expect(app.acts).toEqual([
    { do: "press", x: 200, y: 100 },
    { do: "drag", x: 0, y: 0, to_x: 2000, to_y: 1000 },
    { do: "key", key: 0x53, ctrl: true },
    { do: "scroll", x: 20, y: 20, notches: -2 },
  ]);
  expect(await app.ask({ tool: "act", action: "click", at: "1001,1" })).toEqual({ text: expect.stringContaining("Nothing was done"), failed: true });
  expect(app.acts).toHaveLength(4);
});

it("claude_hears_why_the_app_never_opened", async () => {
  const app = await show({}, { opens: [] });
  const answer = app.ask(open);
  await waitFor(() => expect(app.shell.start).toHaveBeenCalled());
  await new Promise((done) => setTimeout(done, 0));
  app.end();
  expect(await answer).toEqual({ text: expect.stringMatching(/ended with code 1 before it had a window.\nIt broke\./), failed: true });
});

it("a_look_waits_for_an_editor_that_is_still_loading", async () => {
  const app = await show({ app: "godot", front: `app:${SESSION}` }, { opens: [] });
  fireEvent.click(await app.findByRole("button", { name: "Open the editor" }));
  await app.findByText("Starting Godot");
  let isAnswered = false;
  const answer = app.ask({ tool: "look" }).finally(() => (isAnswered = true));
  await new Promise((done) => setTimeout(done, 250));
  app.tell({ ...EDITOR, title: "Rain" });
  await new Promise((done) => setTimeout(done, 250));
  expect(isAnswered).toBe(false);
  app.tell(EDITOR);
  expect((await answer).image).toBeDefined();
});

it("claude_is_told_what_to_give_when_the_project_or_the_program_is_not_known", async () => {
  const none = await show({}, { projects: [] });
  expect((await none.ask(open)).text).toContain("no project.godot");
  cleanup();
  localStorage.clear();
  const unknown = await show({}, { knows: false });
  expect((await unknown.ask(open)).text).toContain("Give its exe as program");
  expect(unknown.shell.start).not.toHaveBeenCalled();
});

it("what_a_command_runs_opens_a_tab_that_goes_once_it_ended_and_does_not_come_back_when_closed", async () => {
  const app = await show();
  const front = app.front();
  const program: AppProgram = { thread_id: THREAD, session_id: SESSION, app: "godot", pid: 5, program: GODOT, what: command.what };
  app.programs(program);
  await waitFor(() => expect(app.shell.follow).toHaveBeenCalledWith([program]));
  app.tell({ ...GAME, command });
  await waitFor(() => expect(app.tab()).toBeDefined());
  expect(app.front()).toBe(front);
  await app.ends();
  await new Promise((done) => setTimeout(done, 20));
  expect(app.tab()).toBeDefined();
  app.programs();
  app.tell();
  await waitFor(() => expect(app.tab()).toBeUndefined());

  app.tell({ ...GAME, id: "20", command });
  await waitFor(() => expect(app.tab()).toBeDefined());
  fireEvent.click(within(app.tab()!.parentElement!).getByRole("button", { name: /close/i }));
  await waitFor(() => expect(app.tab()).toBeUndefined());
  app.tell({ ...GAME, id: "20", title: "Rain 2 (DEBUG)", command });
  await new Promise((done) => setTimeout(done, 20));
  expect(app.tab()).toBeUndefined();
});

it("the_owner_runs_the_game_or_the_editor_and_picks_between_their_windows", async () => {
  const app = await show({ app: "godot", front: `app:${SESSION}` });
  fireEvent.click(await app.findByRole("button", { name: "Open the editor" }));
  await waitFor(() => expect(app.shell.start).toHaveBeenCalledWith(expect.objectContaining({ editor: true })));
  app.tell(EDITOR);
  await waitFor(() => expect(app.front()).toContain("Godot editor"));
  app.tell(EDITOR, GAME);
  await waitFor(() => expect(app.front()).toContain("Rain"));
  fireEvent.contextMenu(app.tab()!);
  fireEvent.click(await app.findByRole("menuitemradio", { name: "Godot editor" }));
  await waitFor(() => expect(app.front()).toContain("Godot editor"));
  await waitFor(() => expect(app.shell.show).toHaveBeenLastCalledWith("12", expect.anything(), expect.anything()));
});

it("an_editor_is_asked_to_close_and_its_tab_waits_for_what_it_answers", async () => {
  const app = await show({}, { opens: [EDITOR] });
  await app.ask({ tool: "open", app: "godot", editor: true, args: [] });
  await app.ends();
  await waitFor(() => expect(app.shell.close).toHaveBeenCalledWith("12"));
  expect(app.shell.leave).not.toHaveBeenCalled();
  const tab = app.tab()!;
  fireEvent.click(within(tab.parentElement!).getByRole("button", { name: /close/i }));
  await waitFor(() => expect(app.front()).toBe("Godot editor"));
  expect(app.shell.leave).not.toHaveBeenCalled();
  app.tell();
  await waitFor(() => expect(app.tab()).toBeUndefined());
});

it("a_game_claude_runs_again_closes_the_one_before", async () => {
  const app = await show();
  await app.ask(open);
  expect(app.shell.close).not.toHaveBeenCalled();
  app.shell.start.mockImplementation(async () => {
    setTimeout(() => app.tell({ ...GAME, id: "13" }), 0);
    return 8;
  });
  await app.ask(open);
  expect(app.shell.close).toHaveBeenCalledWith("11");
});

it("a_game_whose_window_came_after_app_open_gave_up_is_closed_by_the_next_too", async () => {
  const app = await show({ app: "godot", front: `app:${SESSION}` }, { opens: [] });
  const late = app.ask(open);
  await waitFor(() => expect(app.shell.start).toHaveBeenCalled());
  await app.ends();
  expect((await late).failed).toBe(true);
  app.tell(GAME);
  app.shell.start.mockImplementation(async () => {
    setTimeout(() => app.tell({ ...GAME, id: "13" }), 0);
    return 8;
  });
  await app.ask(open);
  expect(app.shell.close).toHaveBeenCalledWith("11");
});

it("a_program_that_is_gone_is_asked_for_again_and_a_commands_copy_does_not_take_its_place", async () => {
  const app = await show();
  const saved = () => JSON.parse(localStorage.getItem("feresa.apps")!) as object;
  app.tell({ ...GAME, program: String.raw`C:\Temp\godot.exe`, command });
  await waitFor(() => expect(app.tab()).toBeDefined());
  expect(saved()).toEqual({ godot: GODOT });
  app.shell.exists.mockResolvedValue(false);
  expect((await app.ask(open)).text).toContain("does not know yet where Godot is");
  expect(saved()).toEqual({});
});

it("a_run_that_failed_shows_its_last_words_where_it_is_started", async () => {
  const app = await show({ app: "godot", front: `app:${SESSION}` });
  await app.findByRole("button", { name: "Run the game" });
  app.end({ said: "Parse error in main.gd" });
  expect(await app.findByText("Parse error in main.gd")).toBeTruthy();
  app.end({ code: 0, said: "bye" });
  await waitFor(() => expect(app.queryByText("bye")).toBeNull());
});

it("knows_a_godot_by_its_file_and_its_windows_by_their_titles", () => {
  const { isProgram, quiet, label, projectName, isLoading } = APPS.godot;
  expect([GODOT, "godot.exe", "C:/x/Godot_console.exe"].every(isProgram)).toBe(true);
  expect(["C:/godot/other.exe", "C:/godot.txt"].some(isProgram)).toBe(false);
  expect(quiet("C:/Godot_v4_win64_console.exe")).toBe("C:/Godot_v4_win64.exe");
  expect([label(GAME.title), label(EDITOR.title), label("")]).toEqual(["Rain", "Godot editor", "Godot"]);
  expect(projectName('[application]\n\nconfig/name="Rain"\nrun/x=1')).toBe("Rain");
  expect([isLoading("Rain", true), isLoading(EDITOR.title, true), isLoading("Rain", false)]).toEqual([true, false, false]);
});

it("keys_are_named_as_people_write_them", () => {
  expect(keyOf("w")).toEqual({ key: 0x57 });
  expect(keyOf("Ctrl+Shift+F5")).toEqual({ key: 0x74, ctrl: true, shift: true });
  expect(keyOf("ctrl++")).toEqual({ key: 0xbb, ctrl: true });
  expect(() => keyOf("ctrl+wobble")).toThrow("Nothing was done");
  expect(() => keyOf("a+b")).toThrow("Nothing was done");
});

it("a_game_that_does_not_answer_leaves_the_tab_and_can_be_stopped_there", async () => {
  const app = await show();
  app.tell({ ...GAME, command });
  await waitFor(() => expect(app.tab()).toBeDefined());
  fireEvent.click(app.tab()!);
  await waitFor(() => expect(app.shell.show).toHaveBeenLastCalledWith("11", expect.anything(), expect.anything()));
  expect(app.queryByText("Rain does not answer")).toBeNull();

  app.tell({ ...GAME, command, hangs: true });
  await app.findByText("Rain does not answer");
  expect(app.shell.show).toHaveBeenLastCalledWith(null);
  fireEvent.click(app.getByRole("button", { name: "Stop it" }));
  expect(app.shell.stop).toHaveBeenCalledWith("11");

  app.tell({ ...GAME, command });
  await waitFor(() => expect(app.shell.show).toHaveBeenLastCalledWith("11", expect.anything(), expect.anything()));
  expect(app.queryByText("Rain does not answer")).toBeNull();
});

it("a_dialog_over_a_game_gives_the_keyboard_back_only_if_it_took_it_and_the_owner_is_still_here", async () => {
  const app = await show();
  app.tell({ ...GAME, command });
  await waitFor(() => expect(app.tab()).toBeDefined());
  fireEvent.click(app.tab()!);
  const isLaid = () => waitFor(() => expect(app.shell.show).toHaveBeenLastCalledWith("11", expect.anything(), expect.anything()));
  await isLaid();
  const isHere = vi.spyOn(document, "hasFocus");
  const times = async (had: boolean, here: boolean) => {
    app.shell.focus.mockClear();
    app.shell.show.mockImplementation(async (id) => id === null && had);
    isHere.mockReturnValue(here);
    const dialog = document.createElement("div");
    dialog.setAttribute("role", "dialog");
    document.body.append(dialog);
    await waitFor(() => expect(app.shell.show).toHaveBeenLastCalledWith(null), { timeout: 2_000 });
    expect(app.shell.focus).not.toHaveBeenCalled();
    dialog.remove();
    await isLaid();
    await new Promise((done) => setTimeout(done, 20));
    return app.shell.focus.mock.calls;
  };
  expect(await times(true, true)).toEqual([["11"]]);
  expect(await times(false, true)).toEqual([]);
  expect(await times(true, false)).toEqual([]);
});

it("a_game_under_a_name_of_its_own_is_not_taken_for_godots_program", async () => {
  const app = await show({}, { knows: false });
  app.tell({ ...GAME, program: String.raw`C:\rain\Rain.exe`, command });
  await waitFor(() => expect(app.tab()).toBeDefined());
  expect(localStorage.getItem("feresa.apps")).toBeNull();
  app.tell({ ...GAME, id: "13", command });
  await waitFor(() => expect(localStorage.getItem("feresa.apps")).toContain("Godot_v4.7.exe"));
});
