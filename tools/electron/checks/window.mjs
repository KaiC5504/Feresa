// The window and what is around it: the tray, notifications, icons, the title bar, files dropped on it, and what its
// page may not do.

import { mkdirSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { ps, sleep, until } from "../../e2e-lib.mjs";
import { APPS, fail, serve, withApp } from "../app.mjs";
import { startWithMain } from "../main.mjs";

/** Keeps the tray, its menu, and the interface's calls for a notification. */
const WATCH = `
  globalThis.seen = { notified: [] };
  const { Tray, ipcMain } = electron;
  const { setContextMenu } = Tray.prototype;
  Tray.prototype.setContextMenu = function (menu) {
    Object.assign(seen, { tray: this, menu });
    return setContextMenu.call(this, menu);
  };
  const { handle } = ipcMain;
  ipcMain.handle = (channel, answer) => handle.call(ipcMain, channel, (event, ...args) => {
    if (args[0] === "notify") seen.notified.push(args[1].n);
    return answer(event, ...args);
  });
`;
const WINDOW = "electron.BrowserWindow.getAllWindows()[0]";

const USER32 = `
Add-Type -Namespace Win -Name User -MemberDefinition @'
[DllImport("user32.dll")] public static extern IntPtr SendMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
[DllImport("user32.dll")] public static extern int GetWindowLongW(IntPtr h, int i);
[DllImport("user32.dll")] public static extern bool GetIconInfo(IntPtr h, out IconInfo i);
[DllImport("gdi32.dll")] public static extern int GetObjectW(IntPtr h, int size, out Bitmap b);
[DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr c);
[DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref Point p);
public struct Point { public int X, Y; }
public struct IconInfo { public bool IsIcon; public int X, Y; public IntPtr Mask, Color; }
public struct Bitmap { public int Type, Width, Height, WidthBytes; public short Planes, BitsPixel; public IntPtr Bits; }
'@
[void][Win.User]::SetThreadDpiAwarenessContext([IntPtr]-4)
`;

/** The window's style, its icons' sizes, and what Windows takes each point (in the window's own pixels) for. */
function asWindowsSeesIt(hwnd, points) {
  const told = ps(`${USER32}
$h = [IntPtr]${hwnd}
$sizes = foreach ($which in 1, 0) {
  $info = New-Object Win.User+IconInfo; $bits = New-Object Win.User+Bitmap
  $icon = [Win.User]::SendMessageW($h, 0x7F, [IntPtr]$which, [IntPtr]0)
  if ([Win.User]::GetIconInfo($icon, [ref]$info)) { [void][Win.User]::GetObjectW($info.Color, [Runtime.InteropServices.Marshal]::SizeOf($bits), [ref]$bits) }
  $bits.Width
}
$hits = foreach ($at in ${points.map(({ x, y }) => `@(${Math.round(x)}, ${Math.round(y)})`).join(", ")}) {
  $p = New-Object Win.User+Point; $p.X = $at[0]; $p.Y = $at[1]
  [void][Win.User]::ClientToScreen($h, [ref]$p)
  $where = (($p.Y -band 0xFFFF) -shl 16) -bor ($p.X -band 0xFFFF)
  [int][Win.User]::SendMessageW($h, 0x84, [IntPtr]0, [IntPtr]$where)
}
ConvertTo-Json -Compress @{ style = [Win.User]::GetWindowLongW($h, -16); icons = @($sizes); hits = @($hits) }`);
  return JSON.parse(told);
}

export default async function check(says) {
  const web = await serve();
  try {
    await withApp("electron", async (app) => {
      const main = await startWithMain(app, WATCH);
      const { page } = app;
      const isVisible = () => main(`${WINDOW}.isVisible()`);
      const hide = async () => {
        await page.evaluate(() => feresaShell.invoke("window_close"));
        await until("the window to hide", 5_000, async () => !(await isVisible()));
      };

      const labels = () => main("seen.menu.items.map(({ label }) => label).join()");
      if ((await labels()) !== "Open Feresa,Quit Feresa") fail(`the tray's menu has ${await labels()}`);
      if ((await main(`${WINDOW}.getTitle()`)) !== "Feresa Dev") fail("the window has another name");

      // A point of the title bar with nothing but the bar itself.
      const bar = await page.evaluate(() => {
        for (let y = 4; y < 60; y += 4)
          for (let x = 4; x < innerWidth; x += 8) {
            const at = document.elementFromPoint(x, y);
            if (at?.closest("[data-drag-region]") && !at.closest('button, input, a, [role="tab"]')) return { x, y };
          }
      });
      const button = await page.locator(".sidebar-top button, .app-top button").first().boundingBox();
      const scale = await main(`electron.screen.getDisplayMatching(${WINDOW}.getBounds()).scaleFactor`);
      const mainScale = await main("electron.screen.getPrimaryDisplay().scaleFactor");
      const hwnd = await main(`String(${WINDOW}.getNativeWindowHandle().readBigInt64LE())`);
      const points = [bar, { x: button.x + button.width / 2, y: button.y + button.height / 2 }];
      const seen = asWindowsSeesIt(hwnd, points.map(({ x, y }) => ({ x: x * scale, y: y * scale })));
      const [CAPTION, CLIENT] = [2, 1];
      if (seen.hits.join() !== [CAPTION, CLIENT].join()) fail(`Windows takes the title bar and its button for ${seen.hits}`);
      const [HAS_CAPTION, SIZES, MAXIMIZES] = [0xc00000, 0x40000, 0x10000];
      for (const bit of [SIZES, MAXIMIZES]) if (!(seen.style & bit)) fail(`the window's style is ${seen.style.toString(16)}`);
      says(`Windows can snap it and maximise it by its title bar (style ${(seen.style >>> 0).toString(16)}, caption ${Boolean(seen.style & HAS_CAPTION)})`);
      const drawn = (sizes, base, at) => sizes.find((size) => size >= Math.round(base * at));
      const wanted = [
        drawn([24, 30, 36, 42, 48, 54, 60, 72, 84, 96], 24, mainScale),
        drawn([16, 20, 24, 28, 32, 36, 40, 48, 56, 64], 16, scale),
      ];
      if (seen.icons.join() !== wanted.join()) fail(`its icons are ${seen.icons} px, not ${wanted}`);
      says(`its icons are drawn at ${wanted.join(" and ")} px, as the screen shows them`);

      const rights = await page.evaluate(async () => {
        const names = ["geolocation", "camera", "microphone", "notifications", "midi", "clipboard-read", "clipboard-write"];
        return (await Promise.all(names.map(async (name) => `${name} ${(await navigator.permissions.query({ name })).state}`))).join(", ");
      });
      if (rights !== "geolocation denied, camera denied, microphone denied, notifications denied, midi denied, clipboard-read granted, clipboard-write granted")
        fail(`the interface has ${rights}`);
      if (await page.evaluate(() => navigator.mediaDevices.getUserMedia({ audio: true }).then(() => true, () => false))) fail("it may listen");
      says("the interface gets no right but the clipboard");

      const server = createServer();
      const from = new Promise((done) =>
        server.on("upgrade", ({ headers }, socket) => {
          socket.destroy();
          done(headers.origin);
        }),
      );
      await new Promise((done) => server.listen(0, "127.0.0.1", done));
      await page.evaluate((port) => void new WebSocket(`ws://127.0.0.1:${port}`), server.address().port);
      const origin = await from;
      server.close();
      if (origin !== "http://tauri.localhost") fail(`it asks the core as ${origin}`);
      says("it asks the core by a name that older cores know too");

      await app.addProject();
      await app.newSession();
      const files = join(app.root, "dropped");
      mkdirSync(files);
      for (const name of ["kite.txt", "never.txt"]) writeFileSync(join(files, name), "x");
      const [kite, never] = [join(files, "kite.txt"), join(files, "never.txt")];
      const ask = (path) => page.evaluate((path) => feresaShell.invoke("describe_dropped", { path }).then(({ kind }) => kind, () => "refused"), path);
      const box = await page.getByRole("textbox", { name: "Message" }).boundingBox();
      const cdp = await page.context().newCDPSession(page);
      const drag = (type, at, paths) =>
        cdp.send("Input.dispatchDragEvent", { type, ...at, data: { items: [], files: paths, dragOperationsMask: 1 } });
      const onBox = { x: box.x + 20, y: box.y + 10 };
      const isOver = page.locator(".composer-drop");
      await page.evaluate(() => {
        window.drags = [];
        feresaShell.onFileDrag((drag) => window.drags.push(drag));
      });
      await drag("dragEnter", onBox, [kite]);
      await drag("dragOver", onBox, [kite]);
      await isOver.waitFor();
      await drag("drop", onBox, [kite]);
      await page.getByText("kite.txt").first().waitFor();
      const drags = await page.evaluate(() => window.drags);
      const last = drags.at(-1);
      if (last.type !== "drop" || last.paths.join() !== kite || Math.abs(last.x - onBox.x) > 1) fail(`the page heard ${JSON.stringify(drags)}`);
      says("a file dragged in lights up the message box, and is attached when dropped");

      await page.evaluate(async (path) => {
        const transfer = new DataTransfer();
        transfer.items.add(new File(["x"], path));
        for (const type of ["dragover", "drop"]) document.body.dispatchEvent(new DragEvent(type, { dataTransfer: transfer, bubbles: true, cancelable: true }));
        await feresaShell.invoke("dropped", [path]).catch(() => {});
        await feresaShell.invoke("dropped", { paths: [path] }).catch(() => {});
      }, never);
      if ((await ask(never)) !== "refused") fail("the page can read a file nobody dropped");
      await drag("dragEnter", onBox, [never]);
      await drag("dragOver", onBox, [never]);
      await drag("drop", { x: 2, y: 300 }, [never]);
      if ((await until("the drop", 3_000, async () => ((await ask(never)) === "file" ? "file" : undefined))) !== "file") fail("a drop beside the box was not told");
      says("the page cannot say itself that a file was dropped");

      const picked = await page.evaluate(async (folder) => {
        const { id } = await feresaShell.invoke("picker_open", { kind: "files" });
        const { entries } = await feresaShell.invoke("picker_list", { id, path: folder });
        const { path } = entries.find(({ name }) => name === "never.txt");
        const made = await feresaShell.invoke("picker_finish", { id, paths: [`${path}x`] }).then(() => "taken", () => "refused");
        await feresaShell.invoke("picker_finish", { id, paths: [path] });
        return [made, (await feresaShell.invoke("describe_dropped", { path })).kind].join();
      }, files);
      if (picked !== "refused,file") fail(`the picker gave ${picked}`);
      says("the file picker lists a folder and gives only what it listed");

      const show = () => main("seen.tray.emit('click'); undefined");
      await hide();
      await show();
      if (!(await isVisible())) fail("a click on the tray does not show the window");
      await hide();
      const first = app.window;
      app.spawn({ FERESA_NO_FOCUS: "1", FERESA_OFF_SCREEN: "1" });
      const second = app.window;
      app.window = first;
      const ended = new Promise((done) => second.once("exit", () => done(true)));
      await until("the window again", 10_000, isVisible);
      if (!(await Promise.race([ended, sleep(5_000, false)]))) {
        second.kill();
        fail("the second one stays");
      }
      says("a click on the tray shows it again, and so does starting Feresa once more");

      await app.say("hello");
      await page.locator(".chat-row").getByText("ok", { exact: true }).first().waitFor();
      await app.visit(web.address, "Kites");
      const view = await page.locator(".web-page.is-front webview").boundingBox();
      const onPage = { x: view.x + view.width / 2, y: view.y + view.height / 2 };
      const local = join(files, "local.html");
      writeFileSync(local, "<title>Dropped</title>local");
      await drag("dragEnter", { x: 2, y: 300 }, [local]);
      for (const type of ["dragEnter", "dragOver", "drop"]) await drag(type, onPage, [local]);
      await page.getByRole("tab", { name: "Dropped", selected: true }).waitFor();
      says("a file dropped on a page opens in a tab of its own");

      await page.evaluate(() => document.querySelector('[role="tab"]').click());
      await app.say("count to 100 slowly");
      // Playwright also keeps the window in front for the page, so another tab is what hides the chat.
      await page.getByRole("tab", { name: "Dropped" }).click();
      const counts = await main("seen.notified.length");
      await hide();

      const before = web.clicks.length;
      await page.evaluate((to) => {
        const link = Object.assign(document.createElement("a"), { href: to });
        document.body.append(link);
        link.click();
        link.target = "_blank";
        link.click();
        link.remove();
        location.href = to;
      }, `${web.address}clicked`);
      if ((await page.evaluate((to) => window.open(to), `${web.address}clicked`)) !== null) fail("it opened a window");
      await sleep(500);
      if (web.clicks.length > before || !page.url().startsWith(APPS.electron.page)) fail(`the interface went to ${page.url()}`);
      says("the interface never leaves its own page and opens no window");

      // Playwright makes a page believe it is seen and in front.
      await app.browser.close();
      const inPage = (script) => main(`${WINDOW}.webContents.executeJavaScript(${JSON.stringify(script)})`);
      const beats = () =>
        inPage(`new Promise((done) => {
          let count = 0;
          const timer = setInterval(() => count++, 50);
          setTimeout(() => done((clearInterval(timer), count)), 2_000);
        })`);
      const awake = await beats();
      const asked = await until("the notification", 30_000, () => main(`seen.notified[${counts}]`));
      if (asked.kind !== "approval" || !asked.item_id || !asked.thread_id) fail(`it notified ${JSON.stringify(asked)}`);
      if (await isVisible()) fail("the window came back by itself");
      await show();
      await main(`${WINDOW}.webContents.setBackgroundThrottling(true); ${WINDOW}.close(); undefined`);
      const throttled = await beats();
      if (awake < 30 || throttled > awake / 2) fail(`in the tray a timer of 50 ms came ${awake} times in 2 s, ${throttled} when slowed down`);
      says(`closed to the tray it goes on (${awake} beats, ${throttled} as Chromium has it) and asks for a notification with Allow and Deny`);

      const gone = new Promise((done) => app.window.once("exit", () => done(true)));
      await main("seen.menu.items.find(({ label }) => label === 'Quit Feresa').click(); undefined");
      if (!(await isVisible())) fail("Quit does not show the window");
      await until("the question", 5_000, () =>
        inPage(`(() => {
          const quit = [...document.querySelectorAll('[role="dialog"] button')].find(({ textContent }) => textContent === "Quit");
          quit?.click();
          return quit !== undefined;
        })()`),
      );
      main.letGo();
      if (!(await Promise.race([gone, sleep(10_000, false)]))) fail("Quit does not end it");
      says("Quit in the tray asks first while an agent works, then ends the program");
    });
  } finally {
    web.close();
  }
}
