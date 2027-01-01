// A window that takes over from another one stands as that did, draws its page and hears the mouse. The one it replaces
// is behind the others and beyond every screen.

import { spawn } from "node:child_process";
import { chromium, freePort, until } from "../../e2e-lib.mjs";
import { fail, withApp } from "../app.mjs";
import { look } from "../look.mjs";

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

export default async function check(says) {
  await withApp(async (app) => {
    const old = spawn("pwsh", ["-NoProfile", "-Command", OLD], { stdio: ["ignore", "pipe", "inherit"] });
    let browser;
    try {
      const handle = Number(await new Promise((done, failed) => {
        old.stdout.once("data", done);
        old.once("exit", () => failed(new Error("the window to replace did not open")));
      }));
      const port = await freePort();
      const flags = [`--remote-debugging-port=${port}`, "--mute-audio", "--disable-features=CalculateNativeWinOcclusion"];
      app.spawn({ FERESA_NO_FOCUS: "1", FERESA_TAKE_PLACE: "1" }, ["--take-over", String(old.pid), String(handle), ...flags]);
      browser = await until("the debugging port", 30_000, () => chromium.connectOverCDP(`http://127.0.0.1:${port}`), 50);
      const page = await until("the interface", 30_000, async () =>
        browser.contexts().flatMap((context) => context.pages()).find((one) => one.url() === "feresa://app/"),
      );
      await page.locator(".sidebar-top").waitFor();
      let seen;
      const wanted = JSON.stringify({ visible: true, maximized: true, front: false, beyond: true, drawn: true, heard: true });
      await until("the window to show", 10_000, async () => (seen = JSON.stringify(await look(page, app.window.pid))) === wanted).catch(() => fail(`the window is ${seen}`));
      says("a window that takes over from one behind the others stands as that did, draws its page and hears the mouse");
    } finally {
      await browser?.close().catch(() => {});
      old.kill();
    }
  });
}
