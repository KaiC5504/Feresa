// What Windows knows of a program's windows: their place, their shape, whose they are and whether they are hidden.

import { ps } from "../e2e-lib.mjs";

const TYPES = `
Add-Type -TypeDefinition @'
using System; using System.Collections.Generic; using System.Runtime.InteropServices; using System.Text;
public static class Win {
  delegate bool Each(IntPtr h, IntPtr l);
  public struct Box { public int Left, Top, Right, Bottom; }
  public struct Spot { public int X, Y; }
  [DllImport("user32.dll")] static extern bool EnumWindows(Each each, IntPtr l);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] static extern bool IsZoomed(IntPtr h);
  [DllImport("user32.dll")] static extern IntPtr GetWindow(IntPtr h, uint which);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out Box b);
  [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h, out Box b);
  [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr h, ref Spot s);
  [DllImport("user32.dll")] static extern int GetWindowRgn(IntPtr h, IntPtr r);
  [DllImport("user32.dll")] static extern int GetWindowLongW(IntPtr h, int i);
  [DllImport("user32.dll")] static extern int GetClassNameW(IntPtr h, [MarshalAs(UnmanagedType.LPWStr)] StringBuilder s, int most);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool SetProcessDpiAwarenessContext(IntPtr c);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int w, int t, uint how);
  [DllImport("user32.dll")] static extern int SetWindowLongW(IntPtr h, int i, int v);
  public static void Mark(IntPtr h, bool isMaximized) { int style = GetWindowLongW(h, -16); SetWindowLongW(h, -16, isMaximized ? style | 0x1000000 : style & ~0x1000000); }
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int how);
  [DllImport("gdi32.dll")] static extern IntPtr CreateRectRgn(int a, int b, int c, int d);
  [DllImport("gdi32.dll")] static extern int GetRgnBox(IntPtr r, out Box b);
  [DllImport("gdi32.dll")] static extern bool PtInRegion(IntPtr r, int x, int y);
  [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, int what, out int value, int size);
  public static void Aware() { SetProcessDpiAwarenessContext(new IntPtr(-4)); }
  public static string Look(uint wanted, int[] points) {
    var all = new List<string>(); int place = 0;
    EnumWindows((h, l) => {
      place++;
      uint pid; GetWindowThreadProcessId(h, out pid);
      var name = new StringBuilder(64); GetClassNameW(h, name, 64);
      Box b; GetWindowRect(h, out b);
      if (pid != wanted || name.ToString() != "Chrome_WidgetWin_1" || b.Right - b.Left < 300 || b.Bottom - b.Top < 200) return true;
      Box c; GetClientRect(h, out c); Spot o = new Spot(); ClientToScreen(h, ref o);
      int cloaked; DwmGetWindowAttribute(h, 14, out cloaked, 4);
      IntPtr r = CreateRectRgn(0, 0, 0, 0); int kind = GetWindowRgn(h, r); Box s = new Box(); GetRgnBox(r, out s);
      var inside = new List<string>(); int left = o.X - b.Left, top = o.Y - b.Top;
      for (int i = 0; i + 1 < points.Length; i += 2) inside.Add(kind == 0 || PtInRegion(r, points[i] + left, points[i + 1] + top) ? "true" : "false");
      all.Add("{\\"handle\\":" + h + ",\\"order\\":" + place + ",\\"visible\\":" + B(IsWindowVisible(h)) + ",\\"minimized\\":" + B(IsIconic(h)) + ",\\"maximized\\":" + B(IsZoomed(h)) + ",\\"cloaked\\":" + cloaked
        + ",\\"owner\\":" + GetWindow(h, 4) + ",\\"tool\\":" + B((GetWindowLongW(h, -20) & 0x80) != 0) + ",\\"client\\":[" + o.X + "," + o.Y + "," + c.Right + "," + c.Bottom + "]"
        + ",\\"shape\\":" + (kind == 0 ? "null" : "[" + (s.Left - left) + "," + (s.Top - top) + "," + (s.Right - s.Left) + "," + (s.Bottom - s.Top) + "]") + ",\\"shows\\":[" + String.Join(",", inside) + "]}");
      return true;
    }, IntPtr.Zero);
    return "[" + String.Join(",", all) + "]";
  }
  static string B(bool is_) { return is_ ? "true" : "false"; }
}
'@
[Win]::Aware()
`;

/** The windows of `pid`, topmost first; `points` are x and y in the window, for each of which `shows` says whether it is part of its shape. */
export const windowsOf = (pid, points = []) => JSON.parse(ps(`${TYPES}[Win]::Look(${pid}, [int[]]@(${points.flat().map(Math.round).join(",")}))`));

/** Gives it another place and size. Windows itself would bring a maximized one onto a screen, so it is only marked as one. */
export const place = (handle, [x, y, width, height], isMaximized = false) =>
  ps(`${TYPES}[Win]::Mark([IntPtr]${handle}, $${isMaximized}); [void][Win]::SetWindowPos([IntPtr]${handle}, [IntPtr]0, ${x}, ${y}, ${width}, ${height}, 0x34)`);

export const SHOW = { minimized: 7, back: 4 };
/** Without giving it the keyboard. */
export const show = (handle, how) => ps(`${TYPES}[void][Win]::ShowWindow([IntPtr]${handle}, ${how})`);
