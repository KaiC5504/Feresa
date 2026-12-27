import { detectHost } from "../shell/host";

const OUTSIDE = new Set(["http:", "https:", "mailto:"]);

/** An HTML file's path, with the place in the page it may point at. */
const PAGE = /\.html?(#.*)?$/i;
/** Asking Windows about a path on a server sends the owner's sign-in there. */
const ON_A_SERVER = /^\s*[\\/]{2}/;
/** One letter before the colon is a drive. */
const SCHEME = /^\s*[a-z][a-z\d+.-]+:/i;
/** A bare file name with a line, as in `a.md:12`, which starts like a scheme. */
const NAME_WITH_LINE = /^\s*[^\s:\\/?#]+\.[\w-]+:\d+(?:[:-]\d+)*\s*$/;
const FILE = /^file:/i;

function decoded(text: string) {
  try {
    return decodeURIComponent(text);
  } catch {
    return text;
  }
}

/** The path a `file:` address stands for, if it is on one of this computer's drives. */
function pathOf(address: string): string | undefined {
  if (!URL.canParse(address)) return undefined;
  const { hostname, pathname, hash } = new URL(address);
  const path = decoded(pathname).slice(1);
  return hostname === "" && /^[a-z]:[\\/]/i.test(path) ? path + decoded(hash) : undefined;
}

/** Whether `text` is an address or a folder on a server, not a path on one of this computer's drives. */
export const isElsewhere = (text: string) => ON_A_SERVER.test(text) || (SCHEME.test(text) && !NAME_WITH_LINE.test(text));

/** A `file:` address as the path it stands for, if it stands for one here; other text as it is. */
export const asPath = (text: string) => (FILE.test(text) ? pathOf(text) : text);

/** The HTML file `text` names, as written, for the shell to look for; undefined for anything it must not be asked about. */
export function namedPage(text: string): string | undefined {
  const path = asPath(text);
  if (path === undefined || !PAGE.test(path) || isElsewhere(path)) return undefined;
  return /[\0-\x1f]/.test(path) ? undefined : path;
}

/** As `namedPage`, for a link's target, where a space is written `%20`. */
export const linkedPage = (href: string) => namedPage(linkedFile(href));

/** A link's target as text that may name a file, where a space is written `%20`. */
export const linkedFile = (href: string) => (FILE.test(href) ? href : decoded(href));

/** Whether a link leads to a file or a server's folder rather than a site, so it is no link until the shell has found it. */
export const leadsToFile = (href: string) =>
  FILE.test(href) || ON_A_SERVER.test(decoded(href)) || linkedPage(href) !== undefined;

export const isSite = (href: string) => /^https?:/i.test(href) && URL.canParse(href);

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
