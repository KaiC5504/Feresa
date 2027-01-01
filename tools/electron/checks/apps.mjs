// A real Godot in a session's tab, off the screen: Claude opens it, clicks and types in it, the owner looks at it, one
// started by hand is refused and a script's is taken in. Godot is `FERESA_GODOT`, or the one in the owner's tools.

import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { patient, ps, running, sleep, until, within } from "../../e2e-lib.mjs";
import { fail, target, withApp } from "../app.mjs";
import { reachMain } from "../main-process.mjs";
import { forget, installFor, withProgram } from "../staging.mjs";

const TOOLS = "D:/Apps/Dev/Godot";
const inTools = existsSync(TOOLS) ? readdirSync(TOOLS).find((name) => /^godot.*win64\.exe$/i.test(name)) : undefined;
const godot = process.env.FERESA_GODOT ?? (inTools && join(TOOLS, inTools));

/** What Godot's exporter makes a game of. */
const TEMPLATES = join(process.env.APPDATA ?? "", "Godot", "export_templates");
const inTemplates = existsSync(TEMPLATES) ? readdirSync(TEMPLATES).map((version) => join(TEMPLATES, version, "windows_release_x86_64.exe")).find(existsSync) : undefined;
const template = process.env.FERESA_GODOT_TEMPLATE ?? inTemplates;

const PROJECT = `config_version=5
[application]
config/name="Kites"
config/version="${process.pid}"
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
	print(what)
	# An exported game cannot write there.
	if said == null:
		return
	said.store_line(what)
	said.flush()
func _ready() -> void:
	note("ready")
	if OS.get_cmdline_user_args().has("fills"):
		DisplayServer.window_set_mode(DisplayServer.WINDOW_MODE_FULLSCREEN)
		note("fullscreen")
func _process(_delta: float) -> void:
	var hang := OS.get_environment("KITES_HANG")
	while hang != "" and FileAccess.file_exists(hang):
		OS.delay_msec(50)
	if FileAccess.file_exists("res://fills"):
		DirAccess.remove_absolute("res://fills")
		DisplayServer.window_set_mode(DisplayServer.WINDOW_MODE_WINDOWED)
		DisplayServer.window_set_mode(DisplayServer.WINDOW_MODE_FULLSCREEN)
		note("fills")
func _input(event: InputEvent) -> void:
	if event is InputEventMouseButton and event.pressed:
		note("click %d,%d" % [event.position.x, event.position.y])
	if event is InputEventKey and event.pressed and not event.echo:
		note("key %s%s" % [event.as_text_keycode(), " " + char(event.unicode) if event.unicode > 32 else ""])
		if event.keycode == KEY_F9:
			DisplayServer.window_set_mode(DisplayServer.WINDOW_MODE_FULLSCREEN)
			note("fullscreen")
`;

const PRESET = `[preset.0]
name="Windows"
platform="Windows Desktop"
runnable=true
export_filter="all_resources"
[preset.0.options]
`;

const SEEN = `Add-Type -TypeDefinition @'
using System; using System.Collections.Generic; using System.Diagnostics; using System.Runtime.InteropServices; using System.Text; using System.Threading;
public static class Seen {
  delegate bool Each(IntPtr h, IntPtr l);
  struct Box { public int L, T, R, B; }
  [DllImport("user32.dll")] static extern bool EnumWindows(Each each, IntPtr l);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern IntPtr GetWindow(IntPtr h, uint which);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out Box b);
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] static extern int GetClassNameW(IntPtr h, [MarshalAs(UnmanagedType.LPWStr)] StringBuilder s, int most);
  [DllImport("user32.dll")] static extern IntPtr GhostWindowFromHungWindow(IntPtr h);
  [DllImport("user32.dll")] static extern bool IsHungAppWindow(IntPtr h);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool SetProcessDpiAwarenessContext(IntPtr c);
  [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, int a, out int v, int size);
  // Windows draws nothing of a cloaked one.
  static bool IsDrawn(IntPtr h) { int cloaked; DwmGetWindowAttribute(h, 14, out cloaked, 4); return IsWindowVisible(h) && cloaked == 0; }
  [DllImport("winmm.dll")] static extern uint timeBeginPeriod(uint ms);
  static string Class(IntPtr h) { var name = new StringBuilder(64); GetClassNameW(h, name, 64); return name.ToString(); }
  static Dictionary<uint, bool> known = new Dictionary<uint, bool>();
  static bool IsOurs(uint pid, string root) {
    bool ours; if (known.TryGetValue(pid, out ours)) return ours;
    try { ours = Process.GetProcessById((int)pid).MainModule.FileName.StartsWith(root, StringComparison.OrdinalIgnoreCase); } catch { return false; }
    return known[pid] = ours;
  }
  public static string Look(string root) {
    SetProcessDpiAwarenessContext(new IntPtr(-4)); var all = new List<string>();
    EnumWindows((h, l) => {
      if (Class(h) != "Engine") return true;
      uint pid; GetWindowThreadProcessId(h, out pid); if (!IsOurs(pid, root)) return true; Box b; GetWindowRect(h, out b);
      all.Add("{\\"pid\\":" + pid + ",\\"owner\\":" + GetWindow(h, 4) + ",\\"visible\\":" + (IsWindowVisible(h) ? "true" : "false") + ",\\"drawn\\":" + (IsDrawn(h) ? "true" : "false") + ",\\"front\\":" + (GetForegroundWindow() == h ? "true" : "false") + ",\\"at\\":[" + b.L + "," + b.T + "," + (b.R - b.L) + "," + (b.B - b.T) + "]}");
      return true; }, IntPtr.Zero);
    return "[" + String.Join(",", all) + "]";
  }
  public static string Ghosts(string root) {
    SetProcessDpiAwarenessContext(new IntPtr(-4)); var all = new List<string>();
    EnumWindows((h, l) => {
      uint pid; GetWindowThreadProcessId(h, out pid); if (Class(h) != "Engine" || !IsOurs(pid, root)) return true;
      IntPtr ghost = GhostWindowFromHungWindow(h); Box b = new Box();
      if (ghost != IntPtr.Zero) GetWindowRect(ghost, out b);
      all.Add("{\\"hung\\":" + (IsHungAppWindow(h) ? "true" : "false") + ",\\"ghost\\":" + (ghost != IntPtr.Zero ? b.L.ToString() : "null") + "}");
      return true; }, IntPtr.Zero);
    return "[" + String.Join(",", all) + "]";
  }
  public static string Watch(string root) {
    SetProcessDpiAwarenessContext(new IntPtr(-4)); timeBeginPeriod(1);
    var stop = new Thread(() => Console.In.ReadLine()); stop.Start(); Console.WriteLine("watching");
    var clock = Stopwatch.StartNew(); double last = 0, longest = 0, shown = 0, held = 0, front = 0; int looks = 0; bool any = false; var at = new StringBuilder();
    while (stop.IsAlive) {
      bool seen = false, inFront = false; double now = clock.Elapsed.TotalMilliseconds;
      EnumWindows((h, l) => {
        if (Class(h) != "Engine") return true;
        uint pid; GetWindowThreadProcessId(h, out pid); if (!IsOurs(pid, root)) return true;
        any = true; inFront |= GetForegroundWindow() == h; Box b; GetWindowRect(h, out b);
        if (IsDrawn(h) && b.L != -20000) { seen = true; if (at.Length < 400) at.Append(Math.Round(now) + " ms " + b.L + "," + b.T + "; "); }
        return true; }, IntPtr.Zero);
      shown = seen ? shown + now - last : 0; longest = Math.Max(longest, shown); held = inFront ? held + now - last : 0; front = Math.Max(front, held); last = now; looks++;
      Thread.Sleep(1);
    }
    return "{\\"any\\":" + (any ? "true" : "false") + ",\\"front\\":" + Math.Ceiling(front) + ",\\"shown\\":" + Math.Ceiling(longest) + ",\\"looks\\":" + looks + ",\\"at\\":\\"" + at + "\\"}";
  }
}
'@
`;

/** Every window of Godot's class from a program under `root`, with its place, its owner, and whether it is in view. */
const windows = (root) => JSON.parse(ps(`${SEEN}[Seen]::Look('${root}\\')`));

/** The buttons on the taskbar of this part's own games, which Godot names after the project and its version. */
const buttons = () =>
  JSON.parse(
    ps(`Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$element = [Windows.Automation.AutomationElement]; $scope = [Windows.Automation.TreeScope]
$of = { param($name) [Windows.Automation.PropertyCondition]::new($element::ClassNameProperty, $name) }
$all = foreach ($bar in 'Shell_TrayWnd', 'Shell_SecondaryTrayWnd') { foreach ($one in $element::RootElement.FindAll($scope::Children, (& $of $bar))) { $one.FindAll($scope::Descendants, (& $of 'Taskbar.TaskListButtonAutomationPeer')) | ForEach-Object { $_.Current.AutomationId } } }
ConvertTo-Json -Compress @($all)`),
  ).filter((id) => id.includes(`Godot.Kites.${process.pid}`));

/** Whether Windows counts each window as hanging, and where the picture stands that it may show in its place. */
export const ghosts = (root) => JSON.parse(ps(`${SEEN}[Seen]::Ghosts('${root}\\')`));

/** Looks every millisecond or two until its answer is asked for: for how long at most one of these windows was on a screen, and how long in front. */
async function watch(root) {
  const watching = spawn("pwsh", ["-NoProfile", "-Command", `${SEEN}[Seen]::Watch('${root}\\')`], { stdio: ["pipe", "pipe", "inherit"], windowsHide: true });
  let said = "";
  watching.stdout.on("data", (chunk) => (said += chunk));
  await until("the watch to begin", 20_000, () => said.includes("watching"), 50);
  return async () => {
    watching.stdin.end("\n");
    await once(watching, "close");
    return JSON.parse(said.slice(said.indexOf("{")));
  };
}

const PARKED = -20_000;
/** Windows lets a program take the front once nobody has touched the PC for a while, and Feresa gives it back. In milliseconds. */
const GIVEN_BACK = 100;

const inApp = (work, install) => async (says) => {
  if (godot === undefined) fail("there is no Godot to try: give its exe as FERESA_GODOT");
  await withApp(async (app) => {
    try {
      await work(app, { stage: install?.(app).stage, ...(await prepare(app)) }, says);
    } finally {
      // A check that failed half-way leaves its own behind.
      for (const { pid } of windows(app.root)) spawnSync("taskkill", ["/PID", String(pid), "/F"]);
    }
  });
};

export const parts = { claude: inApp(claudes), scripts: inApp(scripts), hangs: inApp(hangs), lives: inApp(lives, installFor) };

async function prepare(app) {
  // Beside a file of this name Godot keeps its settings there, and not with the owner's.
  const tools = join(app.root, "godot");
  mkdirSync(tools);
  const program = join(tools, "godot.exe");
  copyFileSync(godot, program);
  writeFileSync(join(tools, "._sc_"), "");
  for (const [name, text] of [["project.godot", PROJECT], ["main.tscn", SCENE], ["main.gd", SCRIPT]]) writeFileSync(join(app.project, name), text);
  const main = await reachMain(app, 45_000);
  await app.start();
  await app.addProject();
  await app.newSession();
  const mine = () => windows(app.root).filter(({ visible }) => visible);
  const isParked = () => {
    const all = mine();
    return all.length > 0 && all.every(({ at }) => at[0] === PARKED);
  };
  return { main, program, mine, isParked, tab: app.page.getByRole("tab", { name: /Kites|Godot/ }) };
}

/** Has the game, whose tab is not in front, go to a window of its own and then fullscreen, while its windows are watched. */
async function fills(app, isParked, says, when) {
  const said = () => readFileSync(join(app.project, "said.txt"), "utf8").split("fills").length;
  const before = said();
  await until("it to leave the tab", 10_000, isParked);
  const seen = await watch(app.root);
  writeFileSync(join(app.project, "fills"), "");
  await until("the game to go fullscreen", 20_000, () => said() > before);
  await sleep(1_500);
  const { front, shown, looks, at } = await seen();
  if (looks < 200) fail(`the game was not watched: ${looks} looks`);
  if (shown > 0) fail(`a game that was looked at was on the screen at ${at} for ${shown} ms as it went fullscreen behind another tab${when}`);
  if (front > GIVEN_BACK) fail(`it had the front for ${front} ms`);
  if (!isParked()) fail("it was not put back");
  says(`one that was looked at goes fullscreen behind another tab${when}, on the screen for ${shown} ms and in front for ${front} in ${looks} looks`);
}

/** A script that starts what `line` says, with the game's own files kept out of the owner's. */
function script(app, name, line) {
  writeFileSync(join(app.project, name), `@set APPDATA=${app.root}\r\n@set KITES_HANG=${join(app.root, "hang")}\r\n@${line}\r\n`);
  return `start .\\${name}`;
}

/** The game as Godot's exporter leaves it: its own exe with the project in a file beside it. */
function exported(app, program) {
  if (template === undefined) fail("there is no export template to try: give Godot's windows_release_x86_64.exe as FERESA_GODOT_TEMPLATE");
  writeFileSync(join(app.project, "export_presets.cfg"), PRESET);
  const folder = join(app.root, "game");
  mkdirSync(folder);
  const pack = join(folder, "Kites.pck");
  const { stdout, stderr } = spawnSync(program, ["--headless", "--path", app.project, "--export-pack", "Windows", pack], { encoding: "utf8", windowsHide: true });
  if (!existsSync(pack)) fail(`Godot did not export the game:\n${stdout}${stderr}`);
  copyFileSync(template, join(folder, "Kites.exe"));
  return join(folder, "Kites.exe");
}

async function scripts(app, { program, mine, tab }, says) {
  const game = exported(app, program);
  const starts = [
    ["a windowed game", `"${program}" --path "%~dp0." --windowed`],
    ["a fullscreen game", `"${program}" --path "%~dp0." --fullscreen`],
    ["a maximised game", `"${program}" --path "%~dp0." --maximized`],
    ["an exported game", `"${game}" --windowed`],
  ];
  for (const [at, [what, line]] of starts.entries()) {
    const seen = await watch(app.root);
    await app.say(script(app, `play${at}.cmd`, line));
    await tab.waitFor({ timeout: patient(40_000) });
    const taken = await until("the script's window to be taken in", 20_000, () => mine().find(({ owner, at }) => owner !== 0 && at[0] === PARKED));
    if ((await tab.getAttribute("aria-selected")) === "true") fail("its tab came before the chat");
    // Some games change their window once more after that.
    await sleep(1_500);
    const { any, front, shown, looks, at: place } = await seen();
    if (!any || looks < 200) fail(`${what} was not watched: ${looks} looks`);
    if (shown > 0) fail(`${what} was on the screen at ${place} for ${shown} ms`);
    if (front > GIVEN_BACK) fail(`${what} had the front for ${front} ms`);
    says(`${what} that a script starts goes into a tab behind the chat, on the screen for ${shown} ms and in front for ${front} in ${looks} looks`);

    const inBar = buttons();
    if (inBar.length > 0) fail(`${what} has a button on the taskbar while nothing of it is seen: ${inBar}`);

    if (at === 0) {
      const sees = await watch(app.root);
      await tab.click();
      await until("it to be in the tab", 10_000, () => mine().some(({ at }) => at[0] !== PARKED));
      if ((await sees()).shown === 0) fail("the watch does not see a window that is in its tab");
      says("the same watch sees it once it is in front in its tab");
      await until("its button on the taskbar", 5_000, () => buttons().length > 0);
      await app.page.getByRole("tab").first().click();
      await until("its button to go with its tab", 5_000, () => buttons().length === 0);
      says("it has a button on the taskbar only while its tab is in front");
    }
    spawnSync("taskkill", ["/PID", String(taken.pid), "/F"]);
    // One the owner looked at stays, and is closed by hand.
    if (at === 0) await tab.locator("..").getByRole("button", { name: /close/i }).click();
    await tab.waitFor({ state: "detached", timeout: patient(40_000) });
  }
  says("its tab, never looked at, goes when it has ended");
}

/** How long Feresa's own thread takes for what Windows tells the windows around it of, while the game hangs. */
const HELD_UP = 1_000;

async function hangs(app, { main, program, mine, isParked, tab }, says) {
  const turns = async (where) => {
    const all = ["moveTop", "minimize", "restore", "hide", "showInactive"];
    const work = `(electron) => { const window = electron.BrowserWindow.getAllWindows()[0]; return ${JSON.stringify(all)}.map((what) => { const began = Date.now(); window[what](); return Date.now() - began; }); }`;
    const late = sleep(10_000).then(() => fail(`Feresa's window waits for a hanging game ${where}`));
    late.catch(() => {});
    const took = await Promise.race([main(work), late]);
    if (Math.max(...took) > HELD_UP) fail(`Feresa's window was held up ${where}: ${all.map((what, at) => `${what} ${took[at]} ms`).join(", ")}`);
    says(`Feresa's window comes to the front, is minimised and hidden without waiting for a hanging game ${where}`);
  };
  const hang = join(app.root, "hang");
  const notice = app.page.getByText("Kites does not answer");
  const chat = app.page.getByRole("tab").first();
  const isLaid = () => mine().some(({ at }) => at[0] !== PARKED);
  await app.say(script(app, "play.cmd", `"${exported(app, program)}" --windowed`));
  await tab.waitFor({ timeout: patient(40_000) });
  await tab.click();
  await until("it to be in the tab", 20_000, isLaid);

  writeFileSync(hang, "");
  await sleep(500);
  await chat.click();
  // After 3 s it would leave its tab by itself.
  await within("a hanging game to leave with its tab", 2_000, isParked, 100);
  if (await notice.isVisible()) fail("it was given up at once");
  says("a game that hangs goes out of sight with its tab");
  await turns("behind another tab");
  rmSync(hang);
  await tab.click();
  await until("it to be back", 10_000, isLaid);

  writeFileSync(hang, "");
  await sleep(500);
  await turns("in its tab");
  await notice.waitFor({ timeout: patient(10_000) });
  await until("it to leave the tab", 2_000, isParked, 100);
  await app.page.screenshot({ path: join(target, "apps-hangs.png") });
  await until("Windows to count it as hanging", 15_000, () => ghosts(app.root)[0]?.hung);
  await sleep(1_500);
  const [{ ghost }] = ghosts(app.root);
  if (ghost !== null && ghost !== PARKED) fail(`Windows shows a picture of it at ${ghost}`);
  says("it leaves the tab, which says so, and Windows shows no picture in its place");
  rmSync(hang);
  await notice.waitFor({ state: "detached", timeout: patient(10_000) });
  await until("it to be back by itself", 10_000, isLaid);
  says("it comes back by itself once it answers");

  writeFileSync(hang, "");
  await notice.waitFor({ timeout: patient(10_000) });
  const [{ pid }] = mine();
  if (!running(pid)) fail("there is no game to stop");
  await app.page.getByRole("button", { name: "Stop it" }).click();
  await until("it to be stopped", 10_000, () => !running(pid));
  await notice.waitFor({ state: "detached", timeout: patient(10_000) });
  says("Stop it ends its program");
}

/** A game that was never looked at, through an update inside the window and after Feresa's end. */
async function lives(app, { stage, main, program, mine, isParked, tab }, says) {
  const start = async (name) => {
    await app.say(script(app, name, `"${program}" --path "%~dp0." --windowed`));
    await tab.waitFor({ timeout: patient(40_000) });
    const [one] = await until("the script's window to be taken in", 20_000, () => (mine().some(({ owner, at }) => owner !== 0 && at[0] === PARKED) ? mine() : undefined));
    if (one.drawn) fail("a game that nobody looked at is drawn");
    return one;
  };
  const update = async (name) => {
    stage(withProgram(name));
    await until("the update", 60_000, () => main(`() => globalThis.programIs === ${JSON.stringify(name)}`), 50);
    await until("the update's end", 20_000, () => app.page.evaluate(() => globalThis.feresaInterface.swaps === undefined), 50);
    await sleep(1_500);
  };
  const first = await start("first.cmd");
  const seen = await watch(app.root);
  try {
    await update("after");
    const { shown, at } = await seen();
    if (shown > 0) fail(`the update showed the game at ${at} for ${shown} ms`);
    await tab.click();
    await until("the game to be drawn in its tab", 10_000, () => mine().some(({ pid, drawn, at }) => pid === first.pid && drawn && at[0] !== PARKED));
    says("a game nobody looked at stays unseen through an update inside the window, and is there once its tab is in front");
    // An open card holds an update back.
    await app.page.getByRole("button", { name: "Shorten" }).click();
    await update("inFront");
    const isLaid = () => mine().some(({ pid, drawn, at }) => pid === first.pid && drawn && at[0] !== PARKED);
    if (!isLaid()) fail("the update took the game out of its tab");
    says("a game in front in its tab is still there after an update");
    await app.page.getByRole("tab").first().click();
    await update("later");
    await fills(app, isParked, says, " after an update");
    spawnSync("taskkill", ["/PID", String(first.pid), "/F"]);
    await tab.locator("..").getByRole("button", { name: /close/i }).click();
    await tab.waitFor({ state: "detached", timeout: patient(20_000) });

    const second = await start("second.cmd");
    await main((electron) => electron.app.quit()).catch(() => {});
    const left = await until("Feresa to let go of it", 15_000, () => mine().find(({ pid, owner }) => pid === second.pid && owner !== second.owner));
    await sleep(1_500);
    if (!left.drawn || !running(second.pid)) fail("what a script runs did not outlive Feresa");
    says("one that a script runs goes on after Feresa's end, and Windows draws it again");
  } finally {
    forget(["after", "inFront", "later"]);
  }
}

async function claudes(app, { main, program, mine, isParked, tab }, says) {
  const said = () => (existsSync(join(app.project, "said.txt")) ? readFileSync(join(app.project, "said.txt"), "utf8") : "");

  const inWindow = (work) => main(`(electron) => { const window = electron.BrowserWindow.getAllWindows()[0]; ${work}; }`);

  const open = `use app_open ${JSON.stringify({ app: "godot", program })}`;

  const seen = await watch(app.root);
  await app.say(`use app_open ${JSON.stringify({ app: "godot", program, args: ["--", "fills"] })}`);
  await tab.waitFor({ timeout: patient(40_000) });
  await until("the game", 40_000, () => said().includes("ready"));
  await tab.waitFor({ state: "detached", timeout: patient(20_000) });
  await until("the game to end", 15_000, () => mine().length === 0);
  says("what Claude opens closes with its turn when the owner did not look at it");
  const { front, shown, looks, at: place } = await seen();
  if (!said().includes("fullscreen") || looks < 200) fail(`the game that goes fullscreen as it starts was not watched: ${looks} looks, and it said ${said()}`);
  if (shown > 0) fail(`a game that goes fullscreen as it starts was on the screen at ${place} for ${shown} ms`);
  if (front > GIVEN_BACK) fail(`a game that goes fullscreen as it starts had the front for ${front} ms`);
  says(`one that goes fullscreen as it starts was on the screen for ${shown} ms and in front for ${front} in ${looks} looks`);

  rmSync(join(app.project, "said.txt"));
  const acts = [{ action: "click", at: "100,50" }, { action: "press", text: "Ctrl+S" }, { action: "type", text: "h米" }, { action: "press", text: "F9" }];
  // The count asks for permission, and the turn goes on until it has it.
  await app.say([open, ...acts.map((act) => `use app_act ${JSON.stringify(act)}`), "count to 12 slowly"].join("\n"));
  const [first] = await until("Godot's window", 40_000, () => (mine().length > 0 ? mine() : undefined));
  await until("it to be out of sight", 20_000, isParked);
  if (mine().some(({ front }) => front)) fail("it took the front");
  if (mine()[0].owner === 0) fail("Feresa does not keep the window");
  says("Claude opens the project, out of the owner's sight and without the front");
  await until("what Claude did in it", 40_000, () => /click \d+,\d+/.test(said()) && said().includes("key Ctrl+S") && / h\n/.test(said()) && said().includes("米")).catch((error) => fail(`${error.message}; the game heard:\n${said()}`));
  says("it clicks, presses Ctrl+S and types there, also what is on no keyboard");

  const middle = await until("the game's picture beside the chat", 10_000, () =>
    app.page.locator(".claude-preview-shot img").evaluate(async (img) => {
      await img.decode();
      const canvas = document.createElement("canvas");
      [canvas.width, canvas.height] = [img.naturalWidth, img.naturalHeight];
      const drawn = canvas.getContext("2d");
      drawn.drawImage(img, 0, 0);
      return [...drawn.getImageData(canvas.width / 2, canvas.height / 2, 1, 1).data];
    }),
  );
  if (Math.abs(middle[0] - 10) > 12 || Math.abs(middle[1] - 199) > 12 || Math.abs(middle[2] - 31) > 12) fail(`its picture is ${middle} in the middle and not green`);
  says("its picture shows the game while no screen does");

  await until("the game to go fullscreen", 20_000, () => said().includes("fullscreen"));
  // It did so at once, and is not to be seen for longer than a look takes.
  await sleep(1_500);
  if (!isParked()) fail(`a game that went fullscreen unseen stands at ${JSON.stringify(mine())}`);
  says("a game that goes fullscreen by itself is put back");

  await inWindow("window.minimize()");
  await sleep(1_500);
  if (!isParked()) fail(`while Feresa is minimised it is ${JSON.stringify(windows(app.root))}`);
  await inWindow("window.restore(); window.showInactive()");
  if (!(await tab.isVisible())) fail("its tab went while Feresa was minimised");
  says("it goes on while Feresa is minimised");

  await tab.click();
  const room = await app.page.locator(".app-room").boundingBox();
  const scale = await app.page.evaluate(() => devicePixelRatio);
  const laid = await until("it to be in the tab", 10_000, () => mine().find(({ at }) => at[0] !== PARKED && Math.abs(at[2] - room.width * scale) <= 2 && Math.abs(at[3] - room.height * scale) <= 2));
  const corner = await inWindow("const { x, y } = electron.screen.dipToScreenRect(window, window.getContentBounds()); return [x, y]");
  const off = [room.x, room.y].map((css, side) => Math.abs(laid.at[side] - corner[side] - css * scale));
  if (Math.max(...off) > 2) fail(`it lies at ${laid.at} over ${corner}, and the tab at ${[room.x, room.y, scale]}`);
  says(`in front it fills the tab: ${laid.at[2]} by ${laid.at[3]}`);

  await app.page.getByRole("tab").first().click();
  await until("it to leave the tab", 10_000, () => isParked());
  await tab.click();
  await until("it to be back", 10_000, () => mine().some(({ at }) => at[0] !== PARKED));
  says("it goes out of sight with its tab and comes back");
  await app.page.getByRole("tab").first().click();
  await fills(app, isParked, says, "");
  await tab.click();
  await until("it to be drawn in the tab again", 10_000, () => mine().some(({ drawn, at }) => drawn && at[0] !== PARKED));

  await tab.locator("..").getByRole("button", { name: /close/i }).click();
  await until("it to close with its tab", 15_000, () => mine().length === 0 && !running(first.pid));
  says("closing the tab closes what Claude opened");

  await app.page.getByRole("button", { name: "Allow once" }).click();
  await app.say(`start "${program}" --path .`);
  await app.page.getByText("Refused.").waitFor({ timeout: patient(20_000) });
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
  // On a full PC opening gives up before the editor is there, which a look goes on waiting for.
  const waits = Array(4).fill("use app_look {}");
  await app.say([`use app_open ${JSON.stringify({ app: "godot", program, editor: true, args: ["res://main.tscn"] })}`, ...waits, ...change].join("\n"));
  const editor = app.page.getByRole("tab", { name: "Godot editor" });
  await editor.waitFor({ timeout: patient(180_000) });
  await app.page.getByRole("button", { name: "Send" }).waitFor({ timeout: patient(60_000) });
  await sleep(6_000);
  if (!(await editor.isVisible()) || mine().length === 0) fail("the editor closed with work that was not saved");
  await editor.click();
  await editor.locator("..").getByRole("button", { name: /close/i }).click();
  await sleep(4_000);
  if (!(await editor.isVisible()) || mine().length === 0) fail("closing its tab lost what was not saved");
  says("an editor with work that is not saved stays until its question is answered");
  spawnSync("taskkill", ["/PID", String(mine()[0].pid), "/F"]);
  await editor.waitFor({ state: "detached", timeout: patient(10_000) });

  await app.newTab("Apps");
  await app.page.getByRole("menuitem", { name: "Godot", exact: true }).click();
  await app.page.getByRole("button", { name: "Run the game" }).click();
  const [last] = await until("the owner's own run in the tab", 40_000, () => (mine().some(({ at }) => at[0] !== PARKED) ? mine() : undefined));
  await inWindow("electron.app.quit()").catch(() => {});
  await until("it to end with Feresa", 15_000, () => !running(last.pid));
  says("the owner runs the game from the tab, and it ends when Feresa quits");
}
