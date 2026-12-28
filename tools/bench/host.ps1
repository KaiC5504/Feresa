# Starts the measured programs on a Windows desktop of their own, which nobody sees and which never takes the
# keyboard, all in one job, and says what they use. Reads one JSON order a line and answers each with one line.
$source = @'
using System; using System.Collections.Generic; using System.IO; using System.Linq; using System.Runtime.InteropServices; using System.Text; using System.Text.Json; using System.Text.Json.Nodes;
public static class BenchHost {
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct Startup { public int cb; public string reserved, desktop, title; public int x, y, w, h, cw, ch, fill, flags; public short show, cb2; public IntPtr r2, i, o, e; }
  [StructLayout(LayoutKind.Sequential)] struct Made { public IntPtr process, thread; public uint pid, tid; }
  [StructLayout(LayoutKind.Sequential)] struct Basic { public long pt, jt; public uint flags; public UIntPtr min, max; public uint active; public UIntPtr affinity; public uint priority, scheduling; }
  [StructLayout(LayoutKind.Sequential)] struct Extended { public Basic basic; public ulong a, b, c, d, e, f; public UIntPtr pm, jm, ppm, pjm; }
  delegate bool Each(IntPtr h, IntPtr l);
  [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)] static extern IntPtr CreateDesktopW(string name, IntPtr dev, IntPtr mode, int flags, uint access, IntPtr sa);
  [DllImport("user32.dll")] static extern bool EnumDesktopWindows(IntPtr desk, Each each, IntPtr l);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] static extern bool CreateProcessW(string app, StringBuilder line, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string cwd, ref Startup s, out Made m);
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern IntPtr CreateJobObjectW(IntPtr sa, string name);
  [DllImport("kernel32.dll", SetLastError = true)] static extern bool AssignProcessToJobObject(IntPtr job, IntPtr p);
  [DllImport("kernel32.dll", SetLastError = true)] static extern bool SetInformationJobObject(IntPtr job, int kind, ref Extended e, int size);
  [DllImport("kernel32.dll")] static extern bool QueryInformationJobObject(IntPtr job, int kind, IntPtr to, int size, IntPtr used);
  [DllImport("kernel32.dll")] static extern bool TerminateJobObject(IntPtr job, uint code);
  [DllImport("kernel32.dll")] static extern uint ResumeThread(IntPtr t);
  [DllImport("kernel32.dll")] static extern bool TerminateProcess(IntPtr p, uint code);
  [DllImport("kernel32.dll")] static extern IntPtr OpenProcess(uint access, bool inherit, uint pid);
  [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
  [DllImport("kernel32.dll")] static extern bool GetSystemTimes(out long idle, out long kernel, out long user);
  [DllImport("ntdll.dll")] static extern int NtQuerySystemInformation(int kind, IntPtr to, int size, out int needed);
  static readonly string deskName = "feresa-bench-" + Environment.ProcessId;
  static IntPtr desk, job;
  static double Now() => (DateTime.UtcNow - DateTime.UnixEpoch).TotalMilliseconds;
  static void Fail(string what) => throw new Exception(what + " failed: " + Marshal.GetLastWin32Error());
  static void NewJob() {
    job = CreateJobObjectW(IntPtr.Zero, null);
    var e = new Extended(); e.basic.flags = 0x2000;
    if (!SetInformationJobObject(job, 9, ref e, Marshal.SizeOf<Extended>())) Fail("job limits");
  }
  static HashSet<uint> InJob() {
    int size = 8 + 8 * 4096; IntPtr at = Marshal.AllocHGlobal(size);
    try {
      if (!QueryInformationJobObject(job, 3, at, size, IntPtr.Zero)) Fail("job list");
      int n = Marshal.ReadInt32(at, 4); var all = new HashSet<uint>();
      for (int i = 0; i < n; i++) all.Add((uint)Marshal.ReadInt64(at, 8 + 8 * i));
      return all;
    } finally { Marshal.FreeHGlobal(at); }
  }
  static JsonNode Start(JsonNode o) {
    var env = new SortedDictionary<string, string>(StringComparer.OrdinalIgnoreCase);
    foreach (var one in o["env"].AsObject()) env[one.Key] = (string)one.Value;
    IntPtr block = Marshal.StringToHGlobalUni(string.Concat(env.Select(e => e.Key + "=" + e.Value + "\0")) + "\0");
    var s = new Startup { cb = Marshal.SizeOf<Startup>(), desktop = "winsta0\\" + deskName }; Made m;
    double began = Now();
    if (!CreateProcessW(null, new StringBuilder((string)o["line"]), IntPtr.Zero, IntPtr.Zero, false, 0x400 | 0x4 | 0x08000000, block, (string)o["cwd"], ref s, out m)) Fail("CreateProcess");
    if (!AssignProcessToJobObject(job, m.process)) { TerminateProcess(m.process, 1); Fail("job assign"); }
    ResumeThread(m.thread); CloseHandle(m.thread); CloseHandle(m.process); Marshal.FreeHGlobal(block);
    return new JsonObject { ["pid"] = m.pid, ["began"] = began };
  }
  static JsonNode Sample() {
    var mine = InJob(); int size = 4 << 20, needed; IntPtr at = Marshal.AllocHGlobal(size);
    while (NtQuerySystemInformation(5, at, size, out needed) != 0) { Marshal.FreeHGlobal(at); size = needed + (1 << 20); at = Marshal.AllocHGlobal(size); }
    var all = new JsonArray(); IntPtr p = at;
    for (;;) {
      int next = Marshal.ReadInt32(p, 0); uint pid = (uint)Marshal.ReadInt64(p, 0x50);
      if (mine.Contains(pid)) all.Add(new JsonObject {
        ["pid"] = pid, ["parent"] = (uint)Marshal.ReadInt64(p, 0x58), ["name"] = Marshal.PtrToStringUni(Marshal.ReadIntPtr(p, 0x40), Marshal.ReadInt16(p, 0x38) / 2),
        ["private"] = Marshal.ReadInt64(p, 0x08), ["commit"] = Marshal.ReadInt64(p, 0xB8), ["cpu"] = (Marshal.ReadInt64(p, 0x28) + Marshal.ReadInt64(p, 0x30)) / 10000.0 });
      if (next == 0) break; p += next;
    }
    Marshal.FreeHGlobal(at);
    return new JsonObject { ["at"] = Now(), ["all"] = all };
  }
  static JsonNode Load() { long i, k, u; GetSystemTimes(out i, out k, out u); return new JsonObject { ["idle"] = i, ["total"] = k + u }; }
  static JsonNode Close() {
    var mine = InJob(); int n = 0;
    EnumDesktopWindows(desk, (h, l) => { uint pid; GetWindowThreadProcessId(h, out pid); if (mine.Contains(pid) && IsWindowVisible(h)) { PostMessageW(h, 0x10, IntPtr.Zero, IntPtr.Zero); n++; } return true; }, IntPtr.Zero);
    return new JsonObject { ["closed"] = n };
  }
  static JsonNode Kill(JsonNode o) {
    var mine = InJob(); int n = 0;
    foreach (var one in o["pids"].AsArray()) { uint pid = (uint)one; if (!mine.Contains(pid)) continue; IntPtr p = OpenProcess(1, false, pid); if (TerminateProcess(p, 1)) n++; CloseHandle(p); }
    return new JsonObject { ["killed"] = n };
  }
  /** A program somebody else started, which a terminal has to. */
  static JsonNode Adopt(JsonNode o) {
    IntPtr p = OpenProcess(0x101, false, (uint)o["pid"]);
    if (!AssignProcessToJobObject(job, p)) Fail("job assign"); CloseHandle(p);
    return new JsonObject { ["adopted"] = true };
  }
  static JsonNode End() { TerminateJobObject(job, 1); for (int i = 0; i < 200 && InJob().Count > 0; i++) System.Threading.Thread.Sleep(25); int left = InJob().Count; CloseHandle(job); NewJob(); return new JsonObject { ["left"] = left }; }
  public static void Run() {
    desk = CreateDesktopW(deskName, IntPtr.Zero, IntPtr.Zero, 0, 0x10000000, IntPtr.Zero); if (desk == IntPtr.Zero) Fail("CreateDesktop");
    NewJob();
    Console.InputEncoding = Encoding.UTF8; string line; Console.Out.WriteLine("{\"ready\":true}"); Console.Out.Flush();
    while ((line = Console.In.ReadLine()) != null) {
      JsonNode answer;
      try {
        var o = JsonNode.Parse(line);
        answer = (string)o["op"] switch { "start" => Start(o), "sample" => Sample(), "load" => Load(), "close" => Close(), "kill" => Kill(o), "adopt" => Adopt(o), "end" => End(), _ => throw new Exception("unknown order") };
      } catch (Exception e) { answer = new JsonObject { ["error"] = e.Message }; }
      Console.Out.WriteLine(answer.ToJsonString()); Console.Out.Flush();
    }
  }
}
'@
Add-Type -TypeDefinition $source
[BenchHost]::Run()
