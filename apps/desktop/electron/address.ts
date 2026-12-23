import { realpathSync, statSync } from "node:fs";
import { isAbsolute, relative, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const SEARCH = "https://www.google.com/search";
const HTML = /\.html?$/i;

function whole(text: string): string | undefined {
  if (!URL.canParse(text)) return undefined;
  const url = new URL(text);
  if (url.protocol === "http:" || url.protocol === "https:") return url.href;
  return url.href === "about:blank" ? url.href : undefined;
}

function file(path: string): string | undefined {
  // A path on a server would send the owner's sign-in there.
  if (!isAbsolute(path) || /^[\\/]{2}/.test(path)) return undefined;
  return statSync(path, { throwIfNoEntry: false })?.isFile() ? pathToFileURL(path).href : undefined;
}

function site(text: string): string | undefined {
  const host = text.split(/[/?#]/, 1)[0]!;
  const isLocal = /^(localhost|127\.0\.0\.1|\[::1\])(:\d+)?$/i.test(host);
  if (/\s/.test(text) || !(isLocal || /^[^\s:@]+\.[^\s:@]+(:\d+)?$/.test(host))) return undefined;
  return whole(`${isLocal ? "http" : "https"}://${text}`);
}

/** The address for what was typed: a file, a site, or a search for the words. */
export function read(typed: string): string {
  const text = typed.trim();
  const bare = text.replace(/^"+|"+$/g, "");
  return file(bare) ?? whole(bare) ?? site(bare) ?? `${SEARCH}?q=${encodeURIComponent(text)}`;
}

/** A web page's file inside the session's own folder, whichever way links lead there. */
export function localPage(workdir: string, path: string): string | undefined {
  try {
    const real = realpathSync(resolve(workdir, path));
    const inside = relative(realpathSync(workdir), real);
    return HTML.test(real) && !inside.startsWith("..") && !isAbsolute(inside) ? file(real) : undefined;
  } catch {
    return undefined;
  }
}

/** The address Claude means: never a search, and of files only a page in the session's folder. */
export function written(workdir: string, address: string): string | undefined {
  const text = address.trim();
  if (/^file:/i.test(text)) {
    try {
      return localPage(workdir, fileURLToPath(text));
    } catch {
      return undefined;
    }
  }
  return whole(text) ?? localPage(workdir, text) ?? (HTML.test(text) && !text.includes("/") ? undefined : site(text));
}

/** Claude's page tools ask nothing, so files other than pages are left to the tools of its own. */
export function isForClaude(url: string): boolean {
  return !/^file:/i.test(url) || HTML.test(new URL(url).pathname);
}

const OUTSIDE = new Set(["http:", "https:", "mailto:"]);
const MAILTO_KEYS = new Set(["to", "cc", "bcc", "subject", "body"]);

/** The link, parsed, if it may go to the system's browser or mail app. The page shows model output and is not trusted to check. */
export function outsideLink(raw: string): string {
  if (raw.length > 8192) throw new Error("This link is too long to open.");
  const url = URL.canParse(raw) ? new URL(raw) : undefined;
  if (url === undefined || !OUTSIDE.has(url.protocol)) throw new Error("Only web and email links open outside Feresa.");
  const { href } = url;
  // The handler gets the link inside its own command line, and mail apps split fields on `;` too.
  const breaksOut = /["\\\s\p{Cc}]/u.test(href);
  const badMail =
    url.protocol === "mailto:" &&
    (url.hash !== "" || url.search.includes(";") || [...url.searchParams.keys()].some((key) => !MAILTO_KEYS.has(key.toLowerCase())));
  if (breaksOut || badMail) throw new Error("This link has parts Feresa will not pass on.");
  return href;
}
