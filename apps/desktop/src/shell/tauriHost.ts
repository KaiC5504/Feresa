import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { createSignal } from "solid-js";
import type { BrowserShell } from "../browser/shell";
import type {
  CoreEndpoint,
  DiskListing,
  DroppedFile,
  DroppedImage,
  Host,
  OpenedPicker,
  ToastAction,
  UpdateReady,
} from "./host";

const NOT_DRAGGABLE = "button, input, a";

/** The shell refuses with a plain string; an Error carries it to the owner's notice. */
function command<T>(name: string, args?: Record<string, unknown>): Promise<T> {
  return invoke<T>(name, args).catch((reason: unknown) => {
    throw new Error(String(reason));
  });
}

/** `listen` answers with its unsubscribe later; this one can be called at once. */
function subscribe<T>(event: string, handler: (payload: T) => void): () => void {
  const stop = listen<T>(event, (message) => handler(message.payload));
  return () => void stop.then((unlisten) => unlisten());
}

function createTauriBrowser(): BrowserShell {
  return {
    open: (id, address, scroll) => command("browser_open", { id, address, scroll }),
    place: (id, area) => command("browser_place", { id, area }),
    focus: (id) => command("browser_focus", { id }),
    holes: (holes) => command("browser_holes", { holes }),
    still: async (id) => (await command<string | null>("browser_still", { id })) ?? undefined,
    go: (id, typed) => command("browser_go", { id, typed }),
    act: (id, action) => command("browser_act", { id, action }),
    find: (id, text, back) => command("browser_find", { id, text, back }),
    endFind: (id) => command("browser_end_find", { id }),
    close: (id) => command("browser_close", { id }),
    localPages: (workdir, paths) => command("browser_local_pages", { workdir, paths }),
    answer: (ask, allow) => command("browser_answer", { ask, allow }),
    permissions: (site) => command("browser_permissions", { site }),
    setPermission: (site, permission, allowed) => command("browser_set_permission", { site, permission, allowed }),
    downloads: () => command("browser_downloads"),
    downloadAct: (id, action) => command("browser_download_act", { id, action }),
    forgetDownloads: () => command("browser_forget_downloads"),
    clearCookies: (site) => command("browser_clear_cookies", { site }),
    settle: () => command("browser_settle"),
    address: (workdir, written) => command("browser_address", { workdir, written }),
    use: (id, task) => command("browser_use", { id, task }),
    rest: (id) => command("browser_rest", { id }),
    picture: (id) => command("browser_picture", { id }),
    tools: (id, level) => command("browser_tools", { id, level }),
    tool: (id, method, params) => command("browser_tool", { id, method, params }),
    screen: (id, screen) => command("browser_screen", { id, screen }),
    onTool: (handler) => subscribe("feresa://browser/tool", handler),
    onState: (handler) => subscribe("feresa://browser/state", handler),
    onOpened: (handler) => subscribe("feresa://browser/opened", handler),
    onClosed: (handler) => subscribe("feresa://browser/closed", handler),
    onKey: (handler) => subscribe("feresa://browser/key", handler),
    onPressed: (handler) => subscribe<null>("feresa://browser/pressed", () => handler()),
    onAsk: (handler) => subscribe("feresa://browser/ask", handler),
    onAskGone: (handler) => subscribe("feresa://browser/ask_gone", handler),
    onDownload: (handler) => subscribe("feresa://browser/download", handler),
    onNotice: (handler) => subscribe("feresa://browser/notice", handler),
    onPicture: (handler) => subscribe("feresa://browser/picture", handler),
  };
}

export function createTauriHost(): Host {
  const appWindow = getCurrentWindow();
  const [isMaximized, setMaximized] = createSignal(false);
  const refresh = () => void appWindow.isMaximized().then(setMaximized);
  refresh();
  void appWindow.onResized(refresh);

  document.addEventListener("mousedown", (event) => {
    if (event.button !== 0 || !(event.target instanceof Element)) return;
    if (event.target.closest("[data-drag-region]") === null || event.target.closest(NOT_DRAGGABLE) !== null) return;
    if (event.detail === 2) void appWindow.toggleMaximize();
    else void appWindow.startDragging();
  });

  return {
    window: {
      minimize: () => void appWindow.minimize(),
      toggleMaximize: () => void appWindow.toggleMaximize(),
      close: () => void appWindow.close(),
      isMaximized,
    },
    browser: createTauriBrowser(),
    coreEndpoint: () => invoke<CoreEndpoint>("core_endpoint"),
    openExternal: (url) => invoke<void>("open_external", { url }),
    hidesPointerWhileTyping: () => invoke<boolean>("hides_pointer_while_typing"),
    notify: (n) => invoke<void>("notify", { n }),
    exit: () => invoke<void>("exit_app"),
    onToast: (handler) => subscribe<ToastAction>("feresa://toast", handler),
    onQuit: (handler) => subscribe<null>("feresa://quit", () => handler()),
    updateStatus: () => command<UpdateReady | null>("update_status"),
    onUpdateReady: (handler) => subscribe<UpdateReady | null>("feresa://update", handler),
    onUpdateAsked: (handler) => subscribe<null>("feresa://update-asked", () => handler()),
    swapUpdate: ({ with_core, seamless }) => command<boolean>("update_swap", { withCore: with_core, seamless }),
    undoUpdate: () => command<void>("update_undo"),
    relaunch: (takeOver) => command<void>("update_relaunch", { takeOver }),
    updateSettled: () => command<void>("update_settled"),
    pageReady: () => command<void>("page_ready"),
    onFileDrag(handler) {
      const stop = getCurrentWebview().onDragDropEvent(({ payload }) => {
        if (payload.type === "leave") return handler({ type: "leave" });
        // The shell reports the point in the window's own pixels.
        const x = payload.position.x / window.devicePixelRatio;
        const y = payload.position.y / window.devicePixelRatio;
        handler(payload.type === "drop" ? { type: "drop", x, y, paths: payload.paths } : { type: "over", x, y });
      });
      return () => void stop.then((unlisten) => unlisten());
    },
    readDroppedImage: (path, maxBytes) => command<DroppedImage>("read_dropped_image", { path, maxBytes }),
    describeDropped: (path) => command<DroppedFile>("describe_dropped", { path }),
    openPicker: (kind) => command<OpenedPicker>("picker_open", { kind }),
    listFolder: (id, path) => command<DiskListing>("picker_list", { id, path }),
    finishPicker: (id, paths) => command<void>("picker_finish", { id, paths }),
    closePicker: (id) => command<void>("picker_close", { id }),
  };
}
