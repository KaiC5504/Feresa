import { readFile } from "node:fs/promises";
import { basename, extname, join, normalize, sep } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { app, type IpcMainInvokeEvent, session } from "electron";
import { Apps } from "./apps/apps";
import { Elsewhere } from "./beside/elsewhere";
import { PagesHost } from "./beside/host";
import { Browser } from "./browser";
import { files } from "./files";
import type { Kept, Old, Running, Starter } from "./kept";
import { Life } from "./life";
import { moveIn } from "./moved";
import { native } from "./native";
import { pictures } from "./pictures";
import { type Commands, ORIGIN, Shell } from "./shell";
import { Simulators } from "./simulator/simulators";
import { STOPPED, stoppedPage } from "./stopped";
import { toasts } from "./toasts";
import { FeresaTray } from "./tray";
import { coreExe, pagesStayAt, Updates } from "./updates";
import { Window } from "./window";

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
  updates.onOffered = (ready) => tray.setUpdateReady(ready !== null);
  const drivesPages = kept === undefined ? pagesStayAt === null : kept.elsewhere === undefined;
  let browser = drivesPages ? new Browser(shell, kept?.browser) : undefined;
  let elsewhere = drivesPages ? undefined : new Elsewhere(shell, `${ORIGIN}${EMPTY}`, pagesCome, kept?.elsewhere);
  const simulators = new Simulators(shell, kept?.simulators);
  const apps = new Apps(shell, kept?.apps);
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
    page_ready: () => {
      elsewhere?.isLoaded();
      return window.commands.page_ready!(undefined as never);
    },
    pages_given: () => ({ mayStay: process.platform === "win32" }),
    ...(browser ?? elsewhere)!.commands,
    ...simulators.commands,
    ...apps.commands,
    ...pictures,
    ...updates.commands,
    // Before anything is swapped or covered by a picture: an update that has begun does not wait as long.
    update_swap: async (args) => {
      for (const until = Date.now() + SETTLES_WITHIN; !isSettled() && Date.now() < until; ) await sleep(50);
      return updates.commands.update_swap!(args);
    },
    // The checks cannot click the tray, and their keys go past this program.
    ...(shell.program.dev
      ? {
          dev_tell: ({ event }: { event: string }) => shell.emit(event, null),
          dev_press: ({ key: keyCode }: { key: string }) => {
            for (const type of ["keyDown", "char", "keyUp"] as const) shell.window?.webContents.sendInputEvent({ type, keyCode });
          },
        }
      : {}),
  };
  let [asked, changing] = [0, 0];
  const isSettled = () => !isEnding && changing === 0 && (browser ?? elsewhere)!.isSettled;
  followPages();

  /** The window from before the update has gone, and its pages open here from now on. */
  function pagesCome() {
    browser = new Browser(shell);
    for (const name of Object.keys(elsewhere!.commands)) delete commands[name];
    elsewhere = undefined;
    Object.assign(commands, browser.commands, { pages_given: () => ({ mayStay: true }) });
    followPages();
  }

  window.onInterfaceGone = async () => {
    // First, as a program that goes back takes over what there is of these.
    apps.commands.app_show!({ id: null } as never);
    browser?.pages.interfaceGone();
    await elsewhere?.interfaceGone();
    window.comeBack(await updates.interfaceGone());
  };

  function followPages() {
    updates.elsewhere = elsewhere;
    updates.hostPages =
      browser &&
      (() => {
        const host = new PagesHost(shell, browser!.pages, () => {
          tray.end();
          window.onClose = () => host.closes();
          window.onInterfaceGone = () => host.interfaceGone();
          // What came before the interface listened again is for the new window's.
          shell.release();
        });
        return host;
      });
  }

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
    if (host === "app" && pathname === STOPPED)
      return new Response(stoppedPage, { headers: { "content-type": TYPES[".html"]!, "content-security-policy": POLICY } });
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
    browser?.pages.downloads.takeOver();
    for (const old of olds) {
      if (old.isBusy() || browser?.pages.downloads.isWith(old.native)) continue;
      olds.delete(old);
      old.native.close();
    }
  });

  // Chromium writes it a few seconds late, and may not get those.
  shell.beforeExit(() => session.defaultSession.flushStorageData());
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
        if (elsewhere !== undefined) await elsewhere.begin(pagesStayAt!).catch((error: Error) => elsewhere!.fail(error));
        // Without it the window opens as new, which is better than not at all.
        else await moveIn(shell, `${ORIGIN}${EMPTY}`, browser!.signIns.folder, browser!.signIns.hasProfile).catch((error: Error) => console.error(error.message));
        window.open(`${ORIGIN}/`);
        updates.prepare();
        const buildTray = () => {
          tray.build();
          tray.followTaskbar();
        };
        // The older window has its own until then.
        if (elsewhere === undefined) buildTray();
        else updates.onTookOver = buildTray;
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
      browser: browser?.keep(),
      elsewhere: elsewhere?.keep(),
      simulators: simulators.keep(),
      apps: apps.keep(),
      olds: [...olds, own],
    }),
    end: () => {
      life.end();
      native.rest();
    },
  };
}
