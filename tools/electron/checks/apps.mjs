// A real Godot in a session's tab, off the screen: Claude opens it, clicks and types in it, the owner looks at it, one
// started by hand is refused and a script's is taken in. Godot is `FERESA_GODOT`, or the one in the owner's tools.

import { spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { ps, running, sleep, until } from "../../e2e-lib.mjs";
import { fail, target, withApp } from "../app.mjs";
import { reachMain } from "../main-process.mjs";

const TOOLS = "D:/Apps/Dev/Godot";
const inTools = existsSync(TOOLS) ? readdirSync(TOOLS).find((name) => /^godot.*win64\.exe$/i.test(name)) : undefined;
const godot = process.env.FERESA_GODOT ?? (inTools && join(TOOLS, inTools));

const PROJECT = `config_version=5
[application]
config/name="Kites"
run/main_scene="res://main.tscn"
[audio]
driver/driver="Dummy"
[display]
window/size/mode=2
`;
const SCENE = `[gd_scene load_steps=2 format=3]
[ext_resource type="Script" path="res://main.gd" id="1"]
[node name="Main" type="Control"]
script = ExtResource("1")
[node name="Back" type="ColorRect" parent="."]
offset_right = 4000.0
offset_bottom = 4000.0
mouse_filter = 2
color = Color(0.04, 0.78, 0.12, 1)
`;
const SCRIPT = `extends Control
var said := FileAccess.open("res://said.txt", FileAccess.WRITE)
func note(what: String) -> void:
	said.store_line(what)
	said.flush()
	print(what)
func _ready() -> void:
	note("ready")
func _input(event: InputEvent) -> void:
	if event is InputEventMouseButton and event.pressed:
		note("click %d,%d" % [event.position.x, event.position.y])
	if event is InputEventKey and event.pressed and not event.echo:
		note("key %s%s" % [event.as_text_keycode(), " " + char(event.unicode) if event.unicode > 32 else ""])
		if event.keycode == KEY_F9:
			DisplayServer.window_set_mode(DisplayServer.WINDOW_MODE_FULLSCREEN)
			note("fullscreen")
`;

/** Every window of Godot's class with its program's id, place, owner, the corner of what that draws, and whether it is in view. */
export const windows = () =>
  JSON.parse(
    ps(`Add-Type -TypeDefinition @'
using System; using System.Collections.Generic; using System.Runtime.InteropServices; using System.Text;
public static class Seen {
  delegate bool Each(IntPtr h, IntPtr l);
  struct Box { public int L, T, R, B; }
  struct Spot { public int X, Y; }
  [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr h, ref Spot s);
  [DllImport("user32.dll")] static extern bool EnumWindows(Each each, IntPtr l);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern IntPtr GetWindow(IntPtr h, uint which);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out Box b);
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] static extern int GetClassNameW(IntPtr h, [MarshalAs(UnmanagedType.LPWStr)] StringBuilder s, int most);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool SetProcessDpiAwarenessContext(IntPtr c);
  public static string Look() {
    SetProcessDpiAwarenessContext(new IntPtr(-4)); var all = new List<string>();
    EnumWindows((h, l) => {
      var name = new StringBuilder(64); GetClassNameW(h, name, 64); if (name.ToString() != "Engine") return true;
      uint pid; GetWindowThreadProcessId(h, out pid); Box b; GetWindowRect(h, out b);
      Spot s = new Spot(); IntPtr owner = GetWindow(h, 4); ClientToScreen(owner, ref s);
      all.Add("{\\"pid\\":" + pid + ",\\"owner\\":" + owner + ",\\"corner\\":[" + s.X + "," + s.Y + "]" + ",\\"visible\\":" + (IsWindowVisible(h) ? "true" : "false") + ",\\"front\\":" + (GetForegroundWindow() == h ? "true" : "false") + ",\\"at\\":[" + b.L + "," + b.T + "," + (b.R - b.L) + "," + (b.B - b.T) + "]}");
      return true; }, IntPtr.Zero);
    return "[" + String.Join(",", all) + "]";
  }
}
'@
[Seen]::Look()`),
  );

const PARKED = -20_000;

export default async function check(says) {
  if (godot === undefined) fail("there is no Godot to try: give its exe as FERESA_GODOT");
  const before = new Set(windows().map(({ pid }) => pid));
  try {
    await withApp((app) => all(app, before, says));
  } finally {
    // A check that failed half-way leaves its own behind.
    for (const { pid } of windows()) if (!before.has(pid)) spawnSync("taskkill", ["/PID", String(pid), "/F"]);
  }
}

async function all(app, before, says) {
  const mine = () => windows().filter(({ pid, visible }) => visible && !before.has(pid));
  const isParked = () => {
    const all = mine();
    return all.length > 0 && all.every(({ at }) => at[0] === PARKED);
  };
  // Beside a file of this name Godot keeps its settings there, and not with the owner's.
  const tools = join(app.root, "godot");
  mkdirSync(tools);
  const program = join(tools, "godot.exe");
  copyFileSync(godot, program);
  writeFileSync(join(tools, "._sc_"), "");
  for (const [name, text] of [["project.godot", PROJECT], ["main.tscn", SCENE], ["main.gd", SCRIPT]]) writeFileSync(join(app.project, name), text);
  const said = () => (existsSync(join(app.project, "said.txt")) ? readFileSync(join(app.project, "said.txt"), "utf8") : "");

  const main = await reachMain(app, 45_000);
  const inWindow = (work) => main(`(electron) => { const window = electron.BrowserWindow.getAllWindows()[0]; ${work}; }`);
  await app.start();
  await app.addProject();
  await app.newSession();
  const tab = app.page.getByRole("tab", { name: /Kites|Godot/ });

  const open = `use app_open ${JSON.stringify({ app: "godot", program })}`;

  await app.say(open);
  await tab.waitFor({ timeout: 40_000 });
  await until("the game", 40_000, () => said().includes("ready"));
  await tab.waitFor({ state: "detached", timeout: 20_000 });
  await until("the game to end", 15_000, () => mine().length === 0);
  says("what Claude opens closes with its turn when the owner did not look at it");

  rmSync(join(app.project, "said.txt"));
  const acts = [{ action: "click", at: "100,50" }, { action: "press", text: "Ctrl+S" }, { action: "type", text: "h米" }, { action: "press", text: "F9" }];
  // The count asks for permission, and the turn goes on until it has it.
  await app.say([open, ...acts.map((act) => `use app_act ${JSON.stringify(act)}`), "count to 12 slowly"].join("\n"));
  const [first] = await until("Godot's window", 40_000, () => (mine().length > 0 ? mine() : undefined));
  await until("it to be out of sight", 20_000, isParked);
  if (mine().some(({ front }) => front)) fail("it took the front");
  if (mine()[0].owner === 0) fail("Feresa does not own the window");
  says("Claude opens the project, out of the owner's sight and without the front");
  await until("what Claude did in it", 40_000, () => /click \d+,\d+/.test(said()) && said().includes("key Ctrl+S") && / h\n/.test(said()) && said().includes("米")).catch((error) => fail(`${error.message}; the game heard:\n${said()}`));
  says("it clicks, presses Ctrl+S and types there, also what is on no keyboard");

  await until("the game to go fullscreen", 20_000, () => said().includes("fullscreen"));
  // It did so at once, and is not to be seen for longer than a look takes.
  await sleep(1_500);
  if (!isParked()) fail(`a game that went fullscreen unseen stands at ${JSON.stringify(mine())}`);
  says("a game that goes fullscreen by itself is put back");

  await inWindow("window.minimize()");
  await sleep(1_500);
  if (!isParked()) fail(`while Feresa is minimised it is ${JSON.stringify(windows().filter(({ pid }) => !before.has(pid)))}`);
  await inWindow("window.restore(); window.showInactive()");
  if (!(await tab.isVisible())) fail("its tab went while Feresa was minimised");
  says("it goes on while Feresa is minimised");

  await tab.click();
  const room = await app.page.locator(".app-room").boundingBox();
  const scale = await app.page.evaluate(() => devicePixelRatio);
  const laid = await until("it to be in the tab", 10_000, () => mine().find(({ at }) => at[0] !== PARKED && Math.abs(at[2] - room.width * scale) <= 2 && Math.abs(at[3] - room.height * scale) <= 2));
  const off = [room.x, room.y].map((css, side) => Math.abs(laid.at[side] - laid.corner[side] - css * scale));
  if (Math.max(...off) > 2) fail(`it lies at ${laid.at} over ${laid.corner}, and the tab at ${[room.x, room.y, scale]}`);
  says(`in front it fills the tab: ${laid.at[2]} by ${laid.at[3]}`);

  await app.page.getByRole("tab").first().click();
  await until("it to leave the tab", 10_000, () => isParked());
  await tab.click();
  await until("it to be back", 10_000, () => mine().some(({ at }) => at[0] !== PARKED));
  says("it goes out of sight with its tab and comes back");

  await tab.locator("..").getByRole("button", { name: /close/i }).click();
  await until("it to close with its tab", 15_000, () => mine().length === 0 && !running(first.pid));
  says("closing the tab closes what Claude opened");

  await app.page.getByRole("button", { name: "Allow once" }).click();
  await app.say(`start "${program}" --path .`);
  await app.page.getByText("Refused.").waitFor({ timeout: 20_000 });
  if (mine().length > 0) fail("a Godot started by hand was let through");
  says("starting it by hand is refused");

  await app.page.getByRole("button", { name: "New tab", exact: true }).click();
  await app.page.getByRole("menuitem", { name: "Apps", exact: true }).click();
  await app.page.screenshot({ path: join(target, "apps-menu.png") });
  await app.page.getByRole("menuitem", { name: "Godot", exact: true }).click();
  await app.page.getByRole("button", { name: "Run the game" }).waitFor();
  await app.page.screenshot({ path: join(target, "apps-start.png") });
  await tab.locator("..").getByRole("button", { name: /close/i }).click();
  says("the + menu opens a tab that offers the game and the editor");

  // The node "Back" in the list of the scene, which is copied and so changes the scene.
  const change = [{ action: "click", at: "62,131" }, { action: "press", text: "Ctrl+D" }].map((act) => `use app_act ${JSON.stringify(act)}`);
  await app.say([`use app_open ${JSON.stringify({ app: "godot", program, editor: true, args: ["res://main.tscn"] })}`, ...change].join("\n"));
  const editor = app.page.getByRole("tab", { name: "Godot editor" });
  await editor.waitFor({ timeout: 60_000 });
  await app.page.getByRole("button", { name: "Send" }).waitFor({ timeout: 60_000 });
  await sleep(6_000);
  if (!(await editor.isVisible()) || mine().length === 0) fail("the editor closed with work that was not saved");
  await editor.click();
  await editor.locator("..").getByRole("button", { name: /close/i }).click();
  await sleep(4_000);
  if (!(await editor.isVisible()) || mine().length === 0) fail("closing its tab lost what was not saved");
  says("an editor with work that is not saved stays until its question is answered");
  spawnSync("taskkill", ["/PID", String(mine()[0].pid), "/F"]);
  await editor.waitFor({ state: "detached", timeout: 10_000 });

  writeFileSync(join(app.project, "play.cmd"), `@"${program}" --path "%~dp0." --windowed --position -20000,-20000\r\n`);
  await app.say("start .\\play.cmd");
  await tab.waitFor({ timeout: 40_000 });
  const taken = await until("the script's window to be taken in", 20_000, () => mine().find(({ owner, at }) => owner !== 0 && at[0] === PARKED));
  if (taken.front) fail("the script's window took the front");
  if ((await tab.getAttribute("aria-selected")) === "true") fail("its tab came before the chat");
  says("one that a script starts goes into a tab behind the chat");

  spawnSync("taskkill", ["/PID", String(taken.pid), "/F"]);
  await tab.waitFor({ state: "detached", timeout: 40_000 });
  says("its tab, never looked at, goes when it has ended");

  await app.newTab("Apps");
  await app.page.getByRole("menuitem", { name: "Godot", exact: true }).click();
  await app.page.getByRole("button", { name: "Run the game" }).click();
  const [last] = await until("the owner's own run in the tab", 40_000, () => (mine().some(({ at }) => at[0] !== PARKED) ? mine() : undefined));
  await inWindow("electron.app.quit()").catch(() => {});
  await until("it to end with Feresa", 15_000, () => !running(last.pid));
  says("the owner runs the game from the tab, and it ends when Feresa quits");
}
