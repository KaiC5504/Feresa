import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { createSignal } from "solid-js";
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
    swapUpdate: (withCore) => command<void>("update_swap", { withCore }),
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
