import type { Notification, ToastAction } from "../src/shell/host";
import { nativeAs } from "./native";
import type { Commands, Shell } from "./shell";
import type { Window } from "./window";

interface Toasts {
  registerAppId(): void;
  showToast(notification: Notification): Promise<void>;
}

const native = nativeAs<Toasts>();

/** Windows' own notifications, with Allow and Deny on one that asks. */
export function toasts(shell: Shell, window: Window): Commands {
  native.registerAppId();
  shell.on("toast", (done: ToastAction) => {
    if (done.action === "open") window.reveal();
    shell.emit("feresa://toast", done);
  });
  return {
    notify: async ({ n }: { n: Notification }) => {
      if (!shell.offScreen) await native.showToast(n);
    },
  };
}
