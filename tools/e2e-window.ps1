# What tools/browser-e2e.mjs asks of the real window: its pixels, whatever covers it on the screen,
# and the native windows inside it. One JSON question a line, one JSON answer back.

Add-Type -AssemblyName System.Drawing.Common
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;

public static class Seen {
    public struct Rect { public int Left, Top, Right, Bottom; }
    public struct Spot { public int X, Y; }
    delegate bool Each(IntPtr window, IntPtr data);
    [DllImport("user32")] static extern bool EnumWindows(Each each, IntPtr data);
    [DllImport("user32")] static extern bool EnumChildWindows(IntPtr parent, Each each, IntPtr data);
    [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr window, out uint pid);
    [DllImport("user32", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr window, StringBuilder text, int most);
    [DllImport("user32", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr window, StringBuilder text, int most);
    [DllImport("user32")] static extern bool GetClientRect(IntPtr window, out Rect rect);
    [DllImport("user32")] static extern bool GetWindowRect(IntPtr window, out Rect rect);
    [DllImport("user32")] static extern bool ScreenToClient(IntPtr window, ref Spot spot);
    [DllImport("user32")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32")] static extern bool IsIconic(IntPtr window);
    [DllImport("user32")] static extern bool ShowWindow(IntPtr window, int how);
    [DllImport("user32")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32")] static extern bool PrintWindow(IntPtr window, IntPtr dc, uint flags);
    [DllImport("user32")] static extern IntPtr GetDC(IntPtr window);
    [DllImport("user32")] static extern int ReleaseDC(IntPtr window, IntPtr dc);
    [DllImport("gdi32")] static extern IntPtr CreateCompatibleDC(IntPtr dc);
    [DllImport("gdi32")] static extern IntPtr CreateCompatibleBitmap(IntPtr dc, int width, int height);
    [DllImport("gdi32")] static extern IntPtr SelectObject(IntPtr dc, IntPtr made);
    [DllImport("gdi32")] static extern bool DeleteDC(IntPtr dc);
    [DllImport("gdi32")] static extern bool DeleteObject(IntPtr made);
    [DllImport("gdi32")] static extern uint GetPixel(IntPtr dc, int x, int y);
    [DllImport("user32")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [DllImport("user32")] static extern bool SetWindowPos(IntPtr window, IntPtr after, int x, int y, int width, int height, uint flags);
    [DllImport("user32")] static extern IntPtr SendMessage(IntPtr window, uint message, IntPtr wparam, IntPtr lparam);
    [DllImport("user32")] static extern bool PostMessage(IntPtr window, uint message, IntPtr wparam, IntPtr lparam);

    const uint ClientWithChildren = 3, NoMoveNoOrderNoActivate = 0x16, ParentNotify = 0x210, MouseMove = 0x200, LeftButtonDown = 0x201, LeftButtonUp = 0x202;
    const int ShowNoActivate = 4;

    public static void InPixels() { SetThreadDpiAwarenessContext(new IntPtr(-4)); }

    static uint PidOf(IntPtr window) { GetWindowThreadProcessId(window, out uint pid); return pid; }
    static string ClassOf(IntPtr window) { var text = new StringBuilder(64); GetClassName(window, text, 64); return text.ToString(); }

    public static long Main(uint pid, string title) {
        long found = 0;
        EnumWindows((window, _) => {
            var text = new StringBuilder(64);
            GetWindowText(window, text, 64);
            if (PidOf(window) != pid || text.ToString() != title) return true;
            found = window.ToInt64();
            return false;
        }, IntPtr.Zero);
        return found;
    }

    public static uint Front() { return PidOf(GetForegroundWindow()); }

    /// Each WebView's own window: its handle, whether it shows, and where it lies in `parent`.
    public static long[][] Views(long parent) {
        var found = new List<long[]>();
        var top = new IntPtr(parent);
        EnumChildWindows(top, (window, _) => {
            if (ClassOf(window) != "WRY_WEBVIEW") return true;
            GetWindowRect(window, out Rect at);
            var from = new Spot { X = at.Left, Y = at.Top };
            ScreenToClient(top, ref from);
            found.Add(new long[] { window.ToInt64(), IsWindowVisible(window) ? 1 : 0, from.X, from.Y, at.Right - at.Left, at.Bottom - at.Top });
            return true;
        }, IntPtr.Zero);
        return found.ToArray();
    }

    /// Hands `look` the window as it is drawn, or nothing when Windows refuses, as it does now and then.
    static bool Look(long of, Action<IntPtr, Rect> look, Action<IntPtr> take = null) {
        var window = new IntPtr(of);
        // The owner's Show desktop minimises it too, off screen as it is.
        if (IsIconic(window)) ShowWindow(window, ShowNoActivate);
        GetClientRect(window, out Rect size);
        var screen = GetDC(IntPtr.Zero);
        var dc = CreateCompatibleDC(screen);
        var picture = CreateCompatibleBitmap(screen, Math.Max(size.Right, 1), Math.Max(size.Bottom, 1));
        var before = SelectObject(dc, picture);
        var drawn = PrintWindow(window, dc, ClientWithChildren);
        if (drawn) look?.Invoke(dc, size);
        SelectObject(dc, before);
        if (drawn) take?.Invoke(picture);
        DeleteObject(picture);
        DeleteDC(dc);
        ReleaseDC(IntPtr.Zero, screen);
        return drawn;
    }

    static int[] At(IntPtr dc, Rect size, int x, int y) {
        var colour = GetPixel(dc, Math.Clamp(x, 0, size.Right - 1), Math.Clamp(y, 0, size.Bottom - 1));
        return new int[] { (int)(colour & 255), (int)(colour >> 8 & 255), (int)(colour >> 16 & 255) };
    }

    public static int[][] Colours(long window, int[][] points) {
        int[][] found = null;
        Look(window, (dc, size) => found = Array.ConvertAll(points, point => At(dc, size, point[0], point[1])));
        return found;
    }

    /// The colours one point goes through, each with when it was first seen.
    public static int[][] Watch(long window, int x, int y, int ms) {
        var seen = new List<int[]>();
        var clock = Stopwatch.StartNew();
        while (clock.ElapsedMilliseconds < ms) {
            var at = (int)clock.ElapsedMilliseconds;
            Look(window, (dc, size) => {
                var now = At(dc, size, x, y);
                var last = seen.Count == 0 ? null : seen[seen.Count - 1];
                if (last == null || last[0] != now[0] || last[1] != now[1] || last[2] != now[2])
                    seen.Add(new int[] { now[0], now[1], now[2], at });
            });
        }
        return seen.ToArray();
    }

    public static bool Copy(long window, Action<IntPtr> take) {
        return Look(window, null, take);
    }

    public static void Resize(long window, int by) {
        GetWindowRect(new IntPtr(window), out Rect at);
        SetWindowPos(new IntPtr(window), IntPtr.Zero, 0, 0, at.Right - at.Left + by, at.Bottom - at.Top + by, NoMoveNoOrderNoActivate);
    }

    /// What Windows tells the windows above one that was clicked.
    public static void Press(long view) { SendMessage(new IntPtr(view), ParentNotify, new IntPtr(LeftButtonDown), IntPtr.Zero); }

    /// A click only the page gets, which leaves the mouse where it is.
    public static void Click(long view, int x, int y) {
        EnumChildWindows(new IntPtr(view), (window, _) => {
            if (ClassOf(window) != "Chrome_WidgetWin_1") return true;
            var at = new IntPtr(y << 16 | x);
            PostMessage(window, MouseMove, IntPtr.Zero, at);
            PostMessage(window, LeftButtonDown, new IntPtr(1), at);
            PostMessage(window, LeftButtonUp, IntPtr.Zero, at);
            return false;
        }, IntPtr.Zero);
    }
}
'@

[Seen]::InPixels()
while ($null -ne ($line = [Console]::In.ReadLine())) {
    try {
        $ask = $line | ConvertFrom-Json
        $answer = switch ($ask.do) {
            'main' { , [Seen]::Main($ask.pid, $ask.title) }
            'front' { , [Seen]::Front() }
            'views' { , [Seen]::Views($ask.window) }
            'colours' { , [Seen]::Colours($ask.window, [int[][]]$ask.points) }
            'watch' { , [Seen]::Watch($ask.window, $ask.x, $ask.y, $ask.ms) }
            'save' { , [Seen]::Copy($ask.window, { param($picture) [Drawing.Image]::FromHbitmap($picture).Save($ask.path) }) }
            'resize' { [Seen]::Resize($ask.window, $ask.by) }
            'press' { [Seen]::Press($ask.window) }
            'click' { [Seen]::Click($ask.window, $ask.x, $ask.y) }
        }
        $said = @{ answer = $answer }
    } catch {
        $said = @{ error = "$_" }
    }
    [Console]::Out.WriteLine((ConvertTo-Json $said -Compress -Depth 4))
}
