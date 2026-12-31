// What Windows shows of a window under test, and whether its page hears the mouse.

import { ps, sleep } from "../e2e-lib.mjs";

/** How it stands, whether it was in front before a click near its middle, and the colour there after it. */
const seen = (handle) =>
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
# A press brings a window to the front, so where it stood is asked first.
$front = [Win.Seen]::GetForegroundWindow() -eq $h
$at = [IntPtr](600 -bor (400 -shl 16))
[void][Win.Seen]::PostMessageW($h, 0x200, [IntPtr]0, $at)
[void][Win.Seen]::PostMessageW($h, 0x201, [IntPtr]1, $at)
[void][Win.Seen]::PostMessageW($h, 0x202, [IntPtr]0, $at)
$box = New-Object Win.Seen+Box; [void][Win.Seen]::GetWindowRect($h, [ref]$box)
$picture = New-Object System.Drawing.Bitmap 1000, 700
$g = [System.Drawing.Graphics]::FromImage($picture); $to = $g.GetHdc(); [void][Win.Seen]::PrintWindow($h, $to, 2); $g.ReleaseHdc($to)
"$([Win.Seen]::IsWindowVisible($h)) $([Win.Seen]::IsZoomed($h)) $front $($box.Left -lt -10000) $($picture.GetPixel(600, 400).Name)"`);

const SHEET = [10, 100, 200];

/** Windows' picture has the sheet in the colours of the monitor's profile, so near is enough: the interface is nowhere so blue. */
const isSheet = (argb) => SHEET.every((part, i) => Math.abs(Number.parseInt(argb.slice(2 + 2 * i, 4 + 2 * i), 16) - part) <= 24);

/** Covers the page in one colour, and says how its window stands and whether it was drawn and heard a click. */
export async function look(page, pid) {
  await page.evaluate((colour) => {
    window.presses = 0;
    addEventListener("mousedown", () => window.presses++, true);
    const sheet = document.createElement("div");
    sheet.id = "look";
    sheet.style = `position:fixed;inset:0;background:rgb(${colour});z-index:99999;-webkit-app-region:no-drag`;
    document.body.append(sheet);
  }, SHEET);
  await sleep(1_500);
  const [visible, maximized, front, beyond, colour] = seen(ps(`(Get-Process -Id ${pid}).MainWindowHandle`)).split(" ");
  await sleep(300);
  const presses = await page.evaluate(() => {
    document.getElementById("look").remove();
    return window.presses;
  });
  const is = (text) => text === "True";
  return { visible: is(visible), maximized: is(maximized), front: is(front), beyond: is(beyond), drawn: isSheet(colour), heard: presses === 1 };
}
