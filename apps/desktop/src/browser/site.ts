const LOCAL_HOSTS = new Set(["localhost", "127.0.0.1", "[::1]"]);
/** Controls, and the marks that turn text around: `exe.gpj` could otherwise show as a picture's name. */
const UNSEEN = /[\u0000-\u001f\u007f-\u009f\u00ad\u061c\u200b-\u200f\u202a-\u202e\u2060-\u2069\ufeff]/g;

/** Text a page or server picked, as it is safe to show. */
export const plain = (text: string) => text.replace(UNSEEN, "");

const read = (url: string) => (URL.canParse(url) ? new URL(url) : undefined);

/** The address without the place in the page, which is the same page. */
export const pageOf = (url: string) => url.split("#", 1)[0]!;

/** One of the owner's own pages: a file, or a server on this PC. */
export function isLocal(url: string): boolean {
  const at = read(url);
  if (at?.protocol === "file:") return true;
  return at !== undefined && /^https?:$/.test(at.protocol) && LOCAL_HOSTS.has(at.hostname);
}

/** The origin that permissions and cookies belong to; a file has none. */
export function siteOf(url: string): string | undefined {
  const at = read(url);
  return at !== undefined && /^https?:$/.test(at.protocol) ? at.origin : undefined;
}

/** A site, or an address on the web, as the owner reads it: `localhost:5173`. */
export const shownSite = (site: string) => plain(site.replace(/^https?:\/\//, "").replace(/\/$/, ""));

/** The site in a question or its permissions, which says when anyone on the way could be answering for it. */
export function shownOrigin(site: string): string {
  if (site.startsWith("file:")) return "A local page";
  return site.startsWith("http:") && !isLocal(site) ? plain(site.replace(/\/$/, "")) : shownSite(site);
}

function filePath(url: string): string {
  const path = pageOf(url).replace(/^file:\/\/(?:\/(?=[a-z]:))?/i, "");
  try {
    return decodeURIComponent(path);
  } catch {
    return path;
  }
}

export const shownAddress = (url: string) => (url.startsWith("file:") ? plain(filePath(url)) : shownSite(url));

export const fileName = (path: string) => plain(path.split(/[\\/]/).pop() || path);

export function shownTitle(page: { url: string; title: string }): string {
  const title = plain(page.title).trim();
  if (title !== "") return title;
  return page.url.startsWith("file:") ? fileName(filePath(page.url)) : shownSite(siteOf(page.url) ?? page.url);
}

const DAY = 24 * 60 * 60 * 1000;

/** The time for today, then the day. */
export function shownWhen(ms: number, now = Date.now()): string {
  const date = new Date(ms);
  if (date.toDateString() === new Date(now).toDateString())
    return date.toLocaleTimeString("en-GB", { hour: "numeric", minute: "2-digit" });
  if (date.toDateString() === new Date(now - DAY).toDateString()) return "Yesterday";
  const thisYear = date.getFullYear() === new Date(now).getFullYear();
  return date.toLocaleDateString("en-GB", { day: "numeric", month: "short", ...(thisYear ? {} : { year: "numeric" }) });
}

const UNITS = ["KB", "MB", "GB", "TB"];

function size(bytes: number): [value: string, unit: string] {
  let value = bytes / 1024;
  let unit = 0;
  while (value >= 999.5 && unit < UNITS.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return [unit === 0 || value >= 99.95 ? `${Math.round(value)}` : value.toFixed(1), UNITS[unit]!];
}

export const shownBytes = (bytes: number) => (bytes < 1024 ? `${Math.max(0, Math.round(bytes))} B` : size(bytes).join(" "));

/** "18.4 of 29.6 MB", with one decimal so a slow download is seen to move. */
export function shownProgress({ received, total }: { received: number; total?: number }): string {
  const [done, unit] = size(received);
  if (total === undefined) return `${done} ${unit}`;
  const [all, allUnit] = size(total);
  return unit === allUnit ? `${done} of ${all} ${unit}` : `${done} ${unit} of ${all} ${allUnit}`;
}

export const shownSpeed = (bytes: number) => `${size(bytes).join(" ")}/s`;

