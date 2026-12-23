// A window that takes over from another one draws its page and hears the mouse. It runs without `FERESA_NO_FOCUS`, which
// takes another way, so the window it replaces is one behind the others and beyond every screen.

import { spawn } from "node:child_process";
import { chromium, freePort, ps, sleep, until } from "../../e2e-lib.mjs";
import { fail, withApp } from "../app.mjs";

const OLD = `
Add-Type -AssemblyName System.Windows.Forms
Add-Type -ReferencedAssemblies System.Windows.Forms, System.Windows.Forms.Primitives, System.ComponentModel.Primitives -TypeDefinition @'
using System; using System.Runtime.InteropServices; using System.Windows.Forms;
public class Quiet : Form {
  [DllImport("user32.dll")] static extern int GetWindowLongW(IntPtr h, int i);
  [DllImport("user32.dll")] static extern int SetWindowLongW(IntPtr h, int i, int v);
  protected override bool ShowWithoutActivation { get { return true; } }
  public void Mark() { SetWindowLongW(Handle, -16, GetWindowLongW(Handle, -16) | 0x1000000); }
}
'@
$form = New-Object Quiet
$form.FormBorderStyle = 'None'; $form.StartPosition = 'Manual'; $form.ShowInTaskbar = $false
$form.SetBounds(-20000, 100, 1200, 800)
$form.Show(); $form.Mark()
[Console]::Out.WriteLine($form.Handle)
[System.Windows.Forms.Application]::Run()
`;

/** How it stands, and the colour in its middle after a click there. */
const look = (handle) =>
  ps(`
Add-Type -Namespace Win -Name Seen -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
[DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr to, uint how);
[DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
[DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr h);
[DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out Box b);
[DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
public struct Box { public int Left, Top, Right, Bottom; }
'@
$h = [IntPtr]${handle}
$at = [IntPtr](600 -bor (400 -shl 16))
[void][Win.Seen]::PostMessageW($h, 0x200, [IntPtr]0, $at)
[void][Win.Seen]::PostMessageW($h, 0x201, [IntPtr]1, $at)
[void][Win.Seen]::PostMessageW($h, 0x202, [IntPtr]0, $at)
$box = New-Object Win.Seen+Box; [void][Win.Seen]::GetWindowRect($h, [ref]$box)
$picture = New-Object System.Drawing.Bitmap 1000, 700
$g = [System.Drawing.Graphics]::FromImage($picture); $to = $g.GetHdc(); [void][Win.Seen]::PrintWindow($h, $to, 2); $g.ReleaseHdc($to)
"$([Win.Seen]::IsWindowVisible($h)) $([Win.Seen]::IsZoomed($h)) $([Win.Seen]::GetForegroundWindow() -eq $h) $($box.Left -lt -10000) $($picture.GetPixel(600, 400).Name)"`);

export default async function check(says) {
  await withApp("electron", async (app) => {
    const old = spawn("pwsh", ["-NoProfile", "-Command", OLD], { stdio: ["ignore", "pipe", "inherit"] });
    let browser;
    try {
      const handle = Number(await new Promise((done, failed) => {
        old.stdout.once("data", done);
        old.once("exit", () => failed(new Error("the window to replace did not open")));
      }));
      const port = await freePort();
      const flags = [`--remote-debugging-port=${port}`, "--mute-audio", "--disable-features=CalculateNativeWinOcclusion"];
      app.spawn({ FERESA_NO_FOCUS: "", FERESA_OFF_SCREEN: "" }, ["--take-over", String(old.pid), String(handle), ...flags]);
      browser = await until("the debugging port", 30_000, () => chromium.connectOverCDP(`http://127.0.0.1:${port}`), 50);
      const page = await until("the interface", 30_000, async () =>
        browser.contexts().flatMap((context) => context.pages()).find((one) => one.url() === "feresa://app/"),
      );
      await page.locator(".sidebar-top").waitFor();
      await page.evaluate(() => {
        window.presses = 0;
        addEventListener("mousedown", () => window.presses++, true);
        const sheet = document.createElement("div");
        sheet.style = "position:fixed;inset:0;background:#0a64c8;z-index:99999;-webkit-app-region:no-drag";
        document.body.append(sheet);
      });
      await sleep(1_500);
      const handleNow = ps(`(Get-Process -Id ${app.window.pid}).MainWindowHandle`);
      const seen = look(handleNow);
      await sleep(300);
      const presses = await page.evaluate(() => window.presses);
      if (seen !== "True True False True ff0a64c8" || presses !== 1)
        fail(`visible, maximised, in front, beyond the screens, colour: ${seen}; it heard ${presses} presses`);
      says("a window that takes over from one behind the others stands as that did, draws its page and hears the mouse");
    } finally {
      await browser?.close().catch(() => {});
      old.kill();
    }
  });
}
