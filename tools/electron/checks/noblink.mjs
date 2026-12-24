// While a window takes the place of the one before, only the old picture or the drawn new window is ever seen: nothing
// white, no part that is still empty and no gap. Maximized, at another scale, and as a window with a size of its own.

import { appendFileSync, copyFileSync, cpSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { cleanUp, clickUpdate, CORE, coreFile, DESKTOP, HELPER, helperFile, processes, ps, scratchLayout, sleep, stamp, start, until } from "../../e2e-lib.mjs";
import { electronPage, fail, launcher, packed, release, target } from "../app.mjs";
import { strangers } from "../frames.mjs";
import { onScreen } from "../onscreen.mjs";
import { placeWindow } from "../place.mjs";

/** The window to replace the old one with, to see what another build of it showed. */
const NEXT = process.env.FERESA_NEXT_WINDOW || packed;
const LAUNCHER = process.env.FERESA_NEXT_LAUNCHER;

/** Further down than a window is made ready at, and lower than any screen's scale brings that one. */
const TOP = 1000;
/** Moves it there, marked as maximized or not: Windows itself would bring a maximized one onto a screen. */
const move = (pid, maximized) =>
  ps(`
Add-Type -Namespace Win -Name Large -MemberDefinition @'
[DllImport("user32.dll")] public static extern int GetWindowLongW(IntPtr h, int i);
[DllImport("user32.dll")] public static extern int SetWindowLongW(IntPtr h, int i, int v);
[DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int w, int t, uint how);
'@
$h = (Get-Process -Id ${pid}).MainWindowHandle
${maximized ? "[void][Win.Large]::SetWindowLongW($h, -16, [Win.Large]::GetWindowLongW($h, -16) -bor 0x1000000)" : ""}
[void][Win.Large]::SetWindowPos($h, [IntPtr]0, -20000, ${TOP}, ${maximized ? "1500, 850" : "1100, 700"}, 0x34)`);

export default async function noblink(says) {
  const nextWindow = join(target, "next-window");
  rmSync(nextWindow, { recursive: true, force: true });
  cpSync(NEXT, nextWindow, { recursive: true });
  appendFileSync(join(nextWindow, "resources", "app", "main.cjs"), "\n// another program");
  const [before, after] = [launcher("before"), LAUNCHER ?? launcher("after")];
  const [, app_version, protocol, schema, least, most] = ps(`& '${join(release, CORE)}' --version`).match(/^feresa-core (\S+) \(protocol (\d+), schema (\d+), helper-protocol (\d+)-(\d+)\)/);

  async function replace(name, { scale, maximized }) {
    const layout = scratchLayout("feresa-electron-noblink-");
    const { install, dataDir, updateDir, started, scratch } = layout;
    try {
      mkdirSync(install, { recursive: true });
      copyFileSync(before, join(install, DESKTOP));
      for (const file of [CORE, HELPER]) copyFileSync(join(release, file), join(install, file));
      placeWindow(packed, "before", dataDir);
      placeWindow(nextWindow, "after", dataDir);
      start(layout, { FERESA_CLAUDE_EXE: join(release, "feresa-fake-claude.exe"), FERESA_LINK_LOOPBACK: "1", FERESA_PHONE_NET: "off", FERESA_TAKE_PLACE: "1", ...(scale ? { FERESA_SCALE: String(scale) } : {}) });
      const { browser, page } = await electronPage(layout, 0);
      await page.getByText("Add a project to start").first().waitFor({ timeout: 30_000 });
      const { pid } = helperFile(layout);
      for (const one of [pid, coreFile(layout).pid]) started.add(one);
      move(processes(DESKTOP).filter(({ path }) => path.toLowerCase().startsWith(join(dataDir, "window").toLowerCase())).sort((a, b) => a.created - b.created)[0].pid, maximized);
      mkdirSync(updateDir, { recursive: true });
      copyFileSync(after, join(updateDir, DESKTOP));
      for (const file of [CORE, HELPER]) copyFileSync(join(install, file), join(updateDir, file));
      appendFileSync(join(updateDir, CORE), "another");
      const stamps = Object.fromEntries([["desktop", DESKTOP], ["core", CORE], ["helper", HELPER]].map(([part, file]) => [part, stamp(join(updateDir, file))]));
      writeFileSync(
        join(updateDir, "manifest.json"),
        JSON.stringify({ app_version, protocol_version: Number(protocol), schema_version: Number(schema), built_ms: Date.now(), ...stamps, helper_protocol: [Number(least), Number(most)], window: "after" }),
      );
      await page.getByRole("status").getByRole("button", { name: "Update", exact: true }).waitFor({ timeout: 90_000 });
      const end = await onScreen(scratch, TOP - 100);
      await sleep(300);
      const clicked = await clickUpdate(page);
      await browser.close().catch(() => {});
      const next = await electronPage(layout, clicked);
      await next.page.getByText("Add a project to start").first().waitFor({ timeout: 30_000 });
      await sleep(3_000);
      const frames = await end();
      await next.browser.close().catch(() => {});
      const seen = [...new Set(frames.map(({ window }) => window))];
      const gaps = frames.filter(({ window }) => window === 0).length;
      const drawn = frames.filter(({ src }) => src);
      const strange = await strangers(drawn, true);
      const worst = Math.max(...strange);
      const keep = process.env.FERESA_KEEP_FRAMES;
      if (keep) {
        mkdirSync(keep, { recursive: true });
        console.log(name, JSON.stringify({ seen, gaps, frames: frames.length, sizes: [...new Set(drawn.map(({ width, height }) => `${width}x${height}`))] }), strange.join(" "));
        drawn.forEach(({ src }, i) => writeFileSync(join(keep, `${name}-${String(i).padStart(3, "0")}-${seen.indexOf(drawn[i].window)}-${strange[i]}.png`), Buffer.from(src.split(",")[1], "base64")));
      }
      if (seen.filter((one) => one !== 0).length !== 3) fail(`${name}: the old window, its picture and the new one were to be seen, and it was ${seen}`);
      if (gaps > 0) fail(`${name}: no window was there in ${gaps} of ${frames.length} pictures`);
      if (worst > 0) fail(`${name}: ${Math.round(worst * 100)} % of a picture was neither the old window nor the new one`);
      return drawn.length;
    } finally {
      await cleanUp(layout);
    }
  }

  const wanted = Object.entries({ maximized: { maximized: true }, scaled: { maximized: true, scale: 1.5 }, sized: { maximized: false } });
  const ended = await Promise.allSettled(wanted.map(([name, how]) => replace(name, how)));
  for (const { reason } of ended) if (reason !== undefined) throw reason;
  const counts = ended.map(({ value }) => value);
  rmSync(nextWindow, { recursive: true, force: true });
  says(`an update that replaces the window shows nothing but the old picture and then the drawn window, maximized, at 150 % and at a size of its own, in ${counts.join(", ")} pictures`);
}
