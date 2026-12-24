// What Windows shows where Feresa's window stands, taken as often as it goes while one window replaces another. The
// windows of the checks lie beyond every screen, so the topmost of them is asked for its picture instead.

import { spawn } from "node:child_process";

const LOOKS = `
Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies System.Drawing.Common, System.Drawing.Primitives, System.Collections, System.Runtime.InteropServices, System.Console, System.Private.Windows.GdiPlus, System.Private.Windows.Core, System.Threading.Thread, System.Diagnostics.Process, System.Linq, System.ComponentModel.Primitives, System.Text.Encoding.Extensions, System.Memory -TypeDefinition @'
using System; using System.Collections.Generic; using System.Drawing; using System.Drawing.Drawing2D; using System.Drawing.Imaging; using System.IO; using System.Runtime.InteropServices; using System.Text; using System.Threading;
public static class Looks {
  delegate bool Each(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(Each each, IntPtr l);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out Box b);
  [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr to, uint how);
  [DllImport("user32.dll")] static extern bool SetProcessDpiAwarenessContext(IntPtr c);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("kernel32.dll")] static extern IntPtr OpenProcess(uint may, bool inherit, uint pid);
  [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern bool QueryFullProcessImageNameW(IntPtr h, uint how, StringBuilder name, ref uint size);
  struct Box { public int Left, Top, Right, Bottom; }
  static readonly Dictionary<uint, string> paths = new Dictionary<uint, string>();
  static string PathOf(uint pid) {
    string known; if (paths.TryGetValue(pid, out known)) return known;
    var name = new StringBuilder(1024); uint size = 1024; IntPtr of = OpenProcess(0x1000, false, pid);
    if (of != IntPtr.Zero) { QueryFullProcessImageNameW(of, 0, name, ref size); CloseHandle(of); }
    return paths[pid] = name.ToString().ToLowerInvariant();
  }
  public static void Run(string folder, int below) {
    SetProcessDpiAwarenessContext(new IntPtr(-4));
    folder = folder.ToLowerInvariant();
    bool ends = false;
    var reads = new Thread(() => { Console.In.ReadLine(); ends = true; }); reads.IsBackground = true; reads.Start();
    var all = new List<string>();
    Console.Out.WriteLine("ready"); Console.Out.Flush();
    while (!ends) {
      IntPtr top = IntPtr.Zero; Box at = new Box();
      EnumWindows((h, l) => {
        Box b; if (!IsWindowVisible(h) || IsIconic(h) || !GetWindowRect(h, out b) || b.Right - b.Left < 500 || b.Bottom - b.Top < 300 || b.Top < below) return true;
        uint pid; GetWindowThreadProcessId(h, out pid);
        if (!PathOf(pid).StartsWith(folder)) return true;
        top = h; at = b; return false;
      }, IntPtr.Zero);
      long now = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
      if (top == IntPtr.Zero) { all.Add(now + "|0|0|0|"); Thread.Sleep(5); continue; }
      using (var whole = new Bitmap(at.Right - at.Left, at.Bottom - at.Top)) {
        bool isTaken; using (var g = Graphics.FromImage(whole)) { IntPtr to = g.GetHdc(); isTaken = PrintWindow(top, to, 2); g.ReleaseHdc(to); }
        // One that closed under the picture leaves it black, and what stood behind it is looked at next.
        if (!isTaken || !IsWindowVisible(top)) continue;
        using (var small = new Bitmap(400, 250)) {
          using (var g = Graphics.FromImage(small)) { g.InterpolationMode = InterpolationMode.NearestNeighbor; g.DrawImage(whole, 0, 0, 400, 250); }
          using (var bytes = new MemoryStream()) { small.Save(bytes, ImageFormat.Png); all.Add(now + "|" + top + "|" + whole.Width + "|" + whole.Height + "|" + Convert.ToBase64String(bytes.ToArray())); }
        }
      }
    }
    foreach (var one in all) Console.Out.WriteLine(one);
  }
}
'@
[Looks]::Run($env:LOOKS_IN, [int]$env:LOOKS_BELOW)`;

/**
 * Looks at the windows of the programs in `folder` that stand further down than `below`, as a window is made ready where
 * nobody sees it, until the returned function is called, which gives the pictures.
 */
export async function onScreen(folder, below) {
  const looks = spawn("pwsh", ["-NoProfile", "-Command", LOOKS], { env: { ...process.env, LOOKS_IN: folder, LOOKS_BELOW: String(below) }, stdio: ["pipe", "pipe", "inherit"] });
  let said = "";
  looks.stdout.setEncoding("utf8");
  const ended = new Promise((done) => looks.once("close", done));
  await new Promise((ready, failed) => {
    looks.stdout.on("data", (text) => {
      said += text;
      if (said.startsWith("ready")) ready();
    });
    looks.once("exit", () => failed(new Error("the program that looks at the screen did not start")));
  });
  return async () => {
    looks.stdin.end("\n");
    await ended;
    return said
      .trim()
      .split(/\r?\n/)
      .slice(1)
      .map((line) => line.split("|"))
      .map(([at, window, width, height, png]) => ({ at: Number(at), window: Number(window), width: Number(width), height: Number(height), src: png && `data:image/png;base64,${png}` }));
  };
}
