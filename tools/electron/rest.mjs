// What each of the window's programs uses while nothing happens: one finished chat in front and the PC's load beside it.

import { patient, ps, sleep } from "../e2e-lib.mjs";
import { tree, withApp } from "./app.mjs";

/**
 * In per cent of one core, over `seconds`. Counted in the processor's own cycles, as Windows' processor times go in
 * steps of 15.6 ms, far more than a program at rest uses at a time.
 */
export function uses(all, seconds) {
  const rows = ps(`
    Add-Type -Namespace Rest -Name Native -MemberDefinition '
      [DllImport("kernel32.dll")] public static extern System.IntPtr OpenProcess(uint access, bool inherit, uint pid);
      [DllImport("kernel32.dll")] public static extern bool QueryProcessCycleTime(System.IntPtr process, out ulong cycles);'
    $perSecond = 1e6 * (Get-ItemPropertyValue 'HKLM:\\HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0' -Name '~MHz')
    $open = ${all.map(({ pid }) => pid).join(",")} | ForEach-Object { [pscustomobject]@{ id = $_; handle = [Rest.Native]::OpenProcess(0x1000, $false, $_) } }
    function Read-Cycles($one) { $cycles = [uint64]0; if (-not [Rest.Native]::QueryProcessCycleTime($one.handle, [ref]$cycles)) { throw "no cycles of $($one.id)" }; $cycles }
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $before = @($open | ForEach-Object { Read-Cycles $_ })
    Start-Sleep -Seconds ${seconds}
    $after = @($open | ForEach-Object { Read-Cycles $_ })
    $took = $clock.Elapsed.TotalSeconds
    for ($i = 0; $i -lt $open.Count; $i++) {
      $kind = if ((Get-CimInstance Win32_Process -Filter "ProcessId=$($open[$i].id)").CommandLine -match '--type=(\\S+)(.*--utility-sub-type=(\\S+))?') { "$($Matches[1]) $($Matches[3])" } else { 'main' }
      "$($open[$i].id)|$kind|$(($after[$i] - $before[$i]) / $perSecond / $took * 100)"
    }`);
  const of = new Map(rows.trim().split(/\r?\n/).map((row) => row.split("|")).map(([pid, kind, percent]) => [Number(pid), { kind: kind.trim(), percent: Number(percent.replace(",", ".")) }]));
  return all.map(({ pid, name }) => ({ pid, name: name.replace(".exe", ""), ...of.get(pid) }));
}

/** An app with one finished chat in front, left alone for a while. */
export const atRest = (work) =>
  withApp(async (app) => {
    await app.start();
    await app.addProject();
    await app.newSession();
    await app.say("say hello");
    await app.page.locator(".chat-row").filter({ hasText: "hello" }).last().waitFor({ timeout: patient(20_000) });
    await app.page.getByRole("button", { name: "Stop", exact: true }).waitFor({ state: "hidden" });
    // The load's readout slows down a minute after the last key or click.
    await sleep(65_000);
    return work(app);
  });

export async function rest(seconds = 60) {
  await atRest(async (app) => {
    const mine = tree(app.window.pid).filter(({ name }) => /^feresa/.test(name) && name !== "feresa-fake-claude.exe");
    const used = uses(mine, seconds);
    console.table(used.map(({ percent, ...one }) => ({ ...one, "% of a core": Number(percent.toFixed(3)) })));
    console.log(`in all ${used.reduce((sum, { percent }) => sum + percent, 0).toFixed(2)} % of a core over ${seconds} s`);
  });
}
