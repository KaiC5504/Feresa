import type { BrowserShell } from "../browser/shell";
import { openSocket } from "../client/ws";
import type { ScreenShell } from "../screen/shell";
import type { AppsShell } from "../apps/shell";
import type { SimulatorShell } from "../simulator/shell";
import type { CoreEndpoint, FileDrag, Host } from "./host";
import { interfaceShows, swapInterface } from "./inPlace";
import type { WindowControls } from "./window";

/** How the page reaches the program around it: commands by name, and events back. */
export interface Bridge {
  /** Refused with a plain string. */
  invoke<T>(command: string, args?: Record<string, unknown>): Promise<T>;
  listen<T>(event: string, handler: (payload: T) => void): () => void;
  window: WindowControls;
  onFileDrag(handler: (drag: FileDrag) => void): () => void;
}

/** The shell refuses with a plain string; an Error carries it to the owner's notice. */
export const commandsOf =
  (bridge: Bridge) =>
  <T>(name: string, args?: Record<string, unknown>): Promise<T> =>
    bridge.invoke<T>(name, args).catch((reason: unknown) => {
      throw new Error(String(reason));
    });

export function createShellBrowser(bridge: Bridge): BrowserShell {
  const command = commandsOf(bridge);
  return {
    engine: "Edge",
    open: (id, address, scroll) => command("browser_open", { id, address, scroll }),
    place: (id, area) => command("browser_place", { id, area }),
    focus: (id) => command("browser_focus", { id }),
    holes: (holes) => command("browser_holes", { holes }),
    still: async (id) => (await command<string | null>("browser_still", { id })) ?? undefined,
    go: (id, typed) => command("browser_go", { id, typed }),
    act: (id, action) => command("browser_act", { id, action }),
    sound: (id, { muted, volume }) => command("browser_sound", { id, muted: muted || volume === 0, silent: muted || volume === 0 }),
    find: (id, text, back) => command("browser_find", { id, text, back }),
    endFind: (id) => command("browser_end_find", { id }),
    close: (id) => command("browser_close", { id }),
    localPages: (workdir, paths) => command("browser_local_pages", { workdir, paths }),
    answer: (ask, allow) => command("browser_answer", { ask, allow }),
    permissions: (site) => command("browser_permissions", { site }),
    setPermission: (site, permission, allowed) => command("browser_set_permission", { site, permission, allowed }),
    blocksAds: (site) => command("browser_blocks_ads", { site }),
    setBlocksAds: (site, on) => command("browser_set_blocks_ads", { site, on }),
    downloads: () => command("browser_downloads"),
    downloadAct: (id, action) => command("browser_download_act", { id, action }),
    forgetDownloads: () => command("browser_forget_downloads"),
    clearCookies: (site) => command("browser_clear_cookies", { site }),
    fromChrome: () => command("browser_from_chrome"),
    settle: (tabs) => command("browser_settle", { tabs }),
    address: (workdir, written) => command("browser_address", { workdir, written }),
    use: (id, task) => command("browser_use", { id, task }),
    rest: (id) => command("browser_rest", { id }),
    picture: (id) => command("browser_picture", { id }),
    tools: (id, level) => command("browser_tools", { id, level }),
    tool: (id, method, params) => command("browser_tool", { id, method, params }),
    screen: (id, screen) => command("browser_screen", { id, screen }),
    // Whoever lays the pages out has to do that first.
    live: (id, view) => command("browser_live_view", { id, view }),
    liveSeen: (id) => command("browser_live_seen", { id }),
    touch: (id, touch) => command("browser_touch", { id, touch }),
    webAddress: (typed) => command("browser_web_address", { typed }),
    onLive: (handler) => bridge.listen("feresa://browser/live", handler),
    onLiveTold: (handler) => bridge.listen("feresa://browser/live-told", handler),
    onLiveOver: (handler) => bridge.listen<null>("feresa://browser/live-over", () => handler()),
    onTool: (handler) => bridge.listen("feresa://browser/tool", handler),
    onState: (handler) => bridge.listen("feresa://browser/state", handler),
    onOpened: (handler) => bridge.listen("feresa://browser/opened", handler),
    onClosed: (handler) => bridge.listen("feresa://browser/closed", handler),
    onSoundLost: (handler) => bridge.listen<null>("feresa://browser/sound-lost", () => handler()),
    onKey: (handler) => bridge.listen("feresa://browser/key", handler),
    onPressed: (handler) => bridge.listen<null>("feresa://browser/pressed", () => handler()),
    onAsk: (handler) => bridge.listen("feresa://browser/ask", handler),
    onAskGone: (handler) => bridge.listen("feresa://browser/ask_gone", handler),
    onDownload: (handler) => bridge.listen("feresa://browser/download", handler),
    onNotice: (handler) => bridge.listen("feresa://browser/notice", handler),
    onCopied: (handler) => bridge.listen("feresa://browser/copied", handler),
    onPicture: (handler) => bridge.listen("feresa://browser/picture", handler),
  };
}

function createShellSimulators(bridge: Bridge): SimulatorShell {
  const command = commandsOf(bridge);
  return {
    list: () => command("simulator_list"),
    show: (udid, claude) => command("simulator_show", { udid, claude }),
    rest: (udid, claude) => command("simulator_rest", { udid, claude }),
    watch: (ports) => command("simulator_watch", { ports }),
    copy: (udid, text) => command("simulator_copy", { udid, text }),
    finish: (udid, isFinished) => command("simulator_finish", { udid, isFinished }),
    leave: (udid) => command("simulator_leave", { udid }),
    shut: (udid) => command("simulator_shut", { udid }),
    order: (udid, order) => command("simulator_order", { udid, order }),
    save: (udid, name) => command("simulator_save", { udid, name }),
    onState: (handler) => bridge.listen("feresa://simulator/state", handler),
    onUsed: (handler) => bridge.listen("feresa://simulator/used", handler),
    onClosed: (handler) => bridge.listen("feresa://simulator/closed", handler),
    onPart: (handler) => bridge.listen("feresa://simulator/part", handler),
  };
}

function createShellApps(bridge: Bridge): AppsShell {
  const command = commandsOf(bridge);
  return {
    follow: (programs) => command("app_follow", { programs }),
    projects: (app, folder) => command("app_projects", { app, folder }),
    exists: (program) => command("app_exists", { program }),
    start: (start) => command("app_start", start),
    show: (id, area, holes) => command("app_show", { id, area, holes }),
    focus: (id) => command("app_focus", { id }),
    look: (id, longest) => command("app_look", { id, longest }),
    act: (id, act) => command("app_act", { id, act }),
    said: (session) => command("app_said", { session }),
    close: (id) => command("app_close", { id }),
    stop: (id) => command("app_stop", { id }),
    leave: (session) => command("app_leave", { session }),
    onWindows: (handler) => bridge.listen("feresa://app/windows", handler),
    onEnded: (handler) => bridge.listen("feresa://app/ended", handler),
  };
}

function createShellScreens(bridge: Bridge): ScreenShell {
  const command = commandsOf(bridge);
  return {
    connect: async (path) => openSocket(await command<CoreEndpoint>("core_endpoint"), path),
    copied: async () => (await command<string | null>("clipboard_text")) ?? undefined,
    save: (name, png) => command("picture_save", { name, png }),
    onSeen(handler) {
      void command<boolean>("window_is_seen").then(handler);
      return bridge.listen("seen", handler);
    },
  };
}

export function createShellHost(bridge: Bridge): Omit<Host, "close"> {
  const command = commandsOf(bridge);
  return {
    window: bridge.window,
    browser: createShellBrowser(bridge),
    simulators: createShellSimulators(bridge),
    apps: createShellApps(bridge),
    screens: createShellScreens(bridge),
    coreEndpoint: () => bridge.invoke("core_endpoint"),
    broughtByUpdate: () => command("update_brought"),
    openExternal: (url) => bridge.invoke("open_external", { url }),
    zoom: (factor) => bridge.invoke("window_zoom", { factor }),
    hidesPointerWhileTyping: () => bridge.invoke("hides_pointer_while_typing"),
    notify: (n) => bridge.invoke("notify", { n }),
    exit: () => bridge.invoke("exit_app"),
    toFront: () => command("window_to_front"),
    onToast: (handler) => bridge.listen("feresa://toast", handler),
    onQuit: (handler) => bridge.listen<null>("feresa://quit", () => handler()),
    updateStatus: () => command("update_status"),
    onUpdateReady: (handler) => bridge.listen("feresa://update", handler),
    onUpdateAsked: (handler) => bridge.listen<null>("feresa://update-asked", () => handler()),
    swapUpdate: ({ with_core, seamless, in_place = false }) =>
      command("update_swap", { withCore: with_core, seamless, inPlace: in_place }),
    nextCore: () => command("update_next_core"),
    coreChanged: () => command("update_core_changed"),
    undoUpdate: () => command("update_undo"),
    relaunch: (takeOver, pagesStay = false) => command("update_relaunch", { takeOver, pagesStay }),
    swapInterface: (withCore, handOver) =>
      swapInterface(
        {
          picture: async () => (await command<string | null>("interface_picture")) ?? undefined,
          hold: () => command("interface_hold"),
          listens: () => command("interface_listens"),
          takeIn: () => command("update_take_in", { withCore }),
          swapped: (shows) => command("update_taken_in", { shows }),
        },
        handOver,
      ),
    updateSettled: () => command("update_settled"),
    pageReady: () => {
      interfaceShows();
      return command("page_ready");
    },
    onFileDrag: (handler) => bridge.onFileDrag(handler),
    readDroppedImage: (path, maxBytes) => command("read_dropped_image", { path, maxBytes }),
    describeDropped: (path) => command("describe_dropped", { path }),
    openPicker: (kind) => command("picker_open", { kind }),
    listFolder: (id, path) => command("picker_list", { id, path }),
    finishPicker: (id, paths) => command("picker_finish", { id, paths }),
    closePicker: (id) => command("picker_close", { id }),
  };
}
