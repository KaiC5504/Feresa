import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { createSignal } from "solid-js";
import type { Host } from "./host";
import { createShellHost } from "./shellHost";

const NOT_DRAGGABLE = "button, input, a";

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

  return createShellHost({
    invoke,
    listen: subscribe,
    window: {
      minimize: () => void appWindow.minimize(),
      toggleMaximize: () => void appWindow.toggleMaximize(),
      close: () => void appWindow.close(),
      isMaximized,
    },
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
  });
}
