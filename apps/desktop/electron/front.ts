import type { Shell } from "./shell";

/**
 * Brings the window back in front once Windows has asked the owner for permission, which can leave another program's
 * there. One that the owner put away meanwhile stays away.
 */
export function comeToFront({ noFocus, isSeen, window }: Pick<Shell, "noFocus" | "isSeen" | "window">) {
  if (noFocus || !isSeen || window === undefined || window.isFocused()) return;
  // Windows lets no program behind another raise its own window, except to stay on top. One that ends that is left above the rest.
  window.setAlwaysOnTop(true);
  window.setAlwaysOnTop(false);
  window.focus();
}
