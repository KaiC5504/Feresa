import { readFile } from "node:fs/promises";
import { basename, extname, join, normalize, sep } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { app, type IpcMainInvokeEvent, session } from "electron";
import { Claude } from "./claude";
import { files } from "./files";
import { FromChrome } from "./fromChrome";
import type { Kept, Old, Running, Starter } from "./kept";
import { Life } from "./life";
import { moveIn } from "./moved";
import { native } from "./native";
import { PARTITION, Pages } from "./pages";
import { pictures } from "./pictures";
import { type Commands, Shell } from "./shell";
import { SignIns } from "./signIns";
import { Simulators } from "./simulator/simulators";
import { toasts } from "./toasts";
import { Tools } from "./tools";
import { FeresaTray } from "./tray";
import { coreExe, Updates } from "./updates";
import { Window } from "./window";

const ORIGIN = "feresa://app";
const EMPTY = "/empty";
/** What is still to be saved gets this long when the program ends. */
const ENDS_WITHIN = 5_000;
/** Chromium now and then takes seconds to end, and in an update the screen stands still meanwhile. */
const GONE_WITHIN = 1_000;
const SWEEPS_EVERY = 1_000;
/** Sign-ins on their way back into the browser take this long at most. */
const SETTLES_WITHIN = 12_000;

const POLICY = [
  "default-src 'self'",
  "connect-src 'self' ws://127.0.0.1:*",
  "img-src 'self' data:",
  "font-src 'self' data:",
  "style-src 'self' 'unsafe-inline'",
].join("; ");
const TYPES: Record<string, string> = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".woff2": "font/woff2",
  ".ttf": "font/ttf",
};

/** Half done, these would be neither the one program's nor the next one's. */
const CHANGES = new Set(["browser_attach", "browser_open", "browser_go", "browser_settle", "browser_clear_cookies", "browser_from_chrome"]);

export const program = () => native.program();

/** With `kept` it goes on from another one, whose window, pages and connections go on as they are. */
export function start(starter: Starter, kept?: Kept): Running {
  const life = new Life();
  try {
    return run(life, starter, kept);
  } catch (error) {
    life.end();
    native.rest();
    // The program from before goes on with the same `kept`, and closes this module with the others.
    const failedAt = Date.now();
    if (kept?.isBack !== true) kept?.olds.push({ native, isBusy: () => Date.now() - failedAt < ENDS_WITHIN });
    throw error;
  }
}

function run(life: Life, starter: Starter, kept: Kept | undefined): Running {
  const shell = new Shell(life, starter, kept?.shell);
  const updates = new Updates(shell, kept?.updates, kept?.isBack);
  const window = new Window(shell, updates.takeOver);
  const tray = new FeresaTray(shell, window, kept?.tray);
  const signIns = new SignIns(shell, kept?.signIns);
  const fromChrome = new FromChrome(shell, signIns, kept?.copied);
  updates.onOffered = (ready) => tray.setUpdateReady(ready !== null);
  const pages = new Pages(shell, kept?.pages);
  const tools = new Tools(shell, pages, kept?.tools);
  const claude = new Claude(shell, pages, tools, kept?.claude);
  const simulators = new Simulators(shell, kept?.simulators);
  const core = () => native.coreEndpoint(coreExe, updates.isAfterUpdate);
  // One that came back is itself among them.
  const olds = new Set((kept?.olds ?? []).filter((old) => old.native !== native));

  const commands: Commands = {
    core_endpoint: async () => {
      // One asked for by an interface on its way out would start the core before the update is done with it.
      await shell.listens();
      const endpoint = await core();
      return updates.wentBack ? { ...endpoint, rolled_back: true } : endpoint;
    },
    ...files,
    ...window.commands,
    ...toasts(shell, window),
    ...pages.commands,
    ...tools.commands,
    ...claude.commands,
    ...signIns.commands,
    ...fromChrome.commands,
    ...signIns.around(pages.commands),
    ...simulators.commands,
    ...pictures,
    ...updates.commands,
    // Before anything is swapped or covered by a picture: an update that has begun does not wait as long.
    update_swap: async (args) => {
      for (const until = Date.now() + SETTLES_WITHIN; !isSettled() && Date.now() < until; ) await sleep(50);
      return updates.commands.update_swap!(args);
    },
    // The checks cannot click the tray.
    ...(shell.program.dev ? { dev_tell: ({ event }: { event: string }) => shell.emit(event, null) } : {}),
  };
  let [asked, changing] = [0, 0];
  const isSettled = () => !isEnding && changing === 0 && signIns.isSettled && fromChrome.isSettled && pages.isSettled;

  const isInterface = ({ senderFrame }: IpcMainInvokeEvent) =>
    senderFrame !== null && senderFrame === shell.window?.webContents.mainFrame && senderFrame.origin === ORIGIN;

  async function command(event: IpcMainInvokeEvent, name: string, args: unknown) {
    const changes = CHANGES.has(name) ? 1 : 0;
    asked++;
    changing += changes;
    try {
      if (!isInterface(event)) throw new Error("Not for this page.");
      if (!Object.hasOwn(commands, name)) throw new Error(`This window has no ${name}.`);
      return { value: await commands[name]!((args ?? {}) as never) };
    } catch (error) {
      return { refused: error instanceof Error ? error.message : String(error) };
    } finally {
      asked--;
      changing -= changes;
    }
  }

  async function serve(request: Request): Promise<Response> {
    const { host, pathname } = new URL(request.url);
    if (host === "app" && pathname === EMPTY) return new Response("<!doctype html>", { headers: { "content-type": TYPES[".html"]! } });
    const name = pathname === "/" ? "index.html" : decodeURIComponent(pathname);
    for (const folder of updates.interfaces) {
      const path = normalize(join(folder, name));
      if (host !== "app" || !path.startsWith(folder + sep)) return new Response(null, { status: 404 });
      const file = await readFile(path).catch(() => undefined);
      if (file === undefined) continue;
      return new Response(new Uint8Array(file), {
        headers: {
          "content-type": TYPES[extname(path)] ?? "application/octet-stream",
          "content-security-policy": POLICY,
          "x-content-type-options": "nosniff",
        },
      });
    }
    return new Response(`${basename(name)} is not there.`, { status: 404 });
  }

  const own: Old = { native, isBusy: () => asked > 0 };
  life.every(SWEEPS_EVERY, () => {
    if (updates.isProving) return;
    pages.takeDownloads();
    for (const old of olds) {
      if (old.isBusy() || pages.downloadsWith(old.native)) continue;
      olds.delete(old);
      old.native.close();
    }
  });

  // Chromium writes these a few seconds late, and may not get those.
  shell.beforeExit(() => [session.defaultSession, session.fromPartition(PARTITION)].forEach((one) => one.flushStorageData()));
  const heard = life.to(app);
  heard.on("will-quit", () => native.endWithin(GONE_WITHIN));
  let ended = false;
  let isEnding = false;
  heard.on("before-quit", (event) => {
    isEnding = true;
    if (ended) return;
    event.preventDefault();
    void Promise.race([shell.finish(), sleep(ENDS_WITHIN)]).then(() => {
      ended = true;
      app.quit();
    });
  });

  // An update that failed leaves the core from before it, which only knows the window it had then.
  const knowAs = () =>
    session.defaultSession.webRequest.onBeforeSendHeaders({ urls: ["ws://127.0.0.1/*"] }, ({ requestHeaders }, answer) =>
      answer({ requestHeaders: { ...requestHeaders, Origin: "http://tauri.localhost" } }),
    );

  if (kept !== undefined || app.requestSingleInstanceLock()) {
    heard.on("second-instance", () => window.reveal());
    heard.on("window-all-closed", () => {
      // `moveIn` closes windows of its own before Feresa's is there.
      if (shell.window !== undefined) app.quit();
    });
    if (kept !== undefined) {
      knowAs();
      window.goOn();
      tray.followTaskbar();
    } else {
      // Starts the core while the window and page load; the page's first ask waits for it.
      core().catch((error: Error) => console.error(error.message));
      void app.whenReady().then(async () => {
        knowAs();
        // Without it the window opens as new, which is better than not at all.
        await moveIn(shell, `${ORIGIN}${EMPTY}`, signIns.folder, signIns.hasProfile).catch((error: Error) => console.error(error.message));
        window.open(`${ORIGIN}/`);
        updates.prepare();
        tray.build();
        tray.followTaskbar();
      });
    }
  } else {
    ended = true;
    app.quit();
  }

  return {
    command,
    dropped: (event, paths) => {
      if (isInterface(event)) native.dropped(paths);
    },
    serve,
    hears: (told) => shell.hears(told),
    emit: (event, payload) => shell.tell(event, payload),
    isSettled,
    keep: () => ({
      shell: shell.keep(),
      updates: updates.keep(),
      tray: tray.keep(),
      signIns: signIns.keep(),
      copied: fromChrome.copied,
      pages: pages.keep(),
      tools: tools.keep(),
      claude: claude.keep(),
      simulators: simulators.keep(),
      olds: [...olds, own],
    }),
    end: () => {
      life.end();
      native.rest();
    },
  };
}
