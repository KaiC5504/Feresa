import { detectHost } from "../shell/host";

const OUTSIDE = new Set(["http:", "https:", "mailto:"]);

/** Opens a link from model output in the system's browser or mail app, never in the app's own window. */
export function openLink(href: string | null) {
  if (href === null) return;
  let url: URL;
  try {
    url = new URL(href);
  } catch {
    return;
  }
  if (!OUTSIDE.has(url.protocol)) return;
  const host = detectHost();
  if (host === undefined) window.open(url.href, "_blank", "noopener,noreferrer");
  else host.openExternal(url.href).catch(() => {});
}
