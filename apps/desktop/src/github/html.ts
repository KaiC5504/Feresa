import createDOMPurify from "dompurify";

// An instance of its own, so its settings change no other sanitising in the app.
const purify = createDOMPurify(window);

const options = {
  // `picture` and `source` go so their `img` is the one image left, with one address to check.
  FORBID_TAGS: ["style", "form", "button", "textarea", "select", "svg", "math", "picture", "source", "audio"],
  FORBID_ATTR: ["style", "id", "name", "srcset", "autoplay"],
  ALLOW_DATA_ATTR: false,
  RETURN_DOM_FRAGMENT: true as const,
};

const GITHUB = "https://github.com/";

/** The window loads nothing from the web: only GitHub's own image hosts, and those through the core. */
export function isGithubImage(src: string): boolean {
  try {
    const url = new URL(src);
    return url.protocol === "https:" && (url.hostname === "github.com" || url.hostname.endsWith(".githubusercontent.com"));
  } catch {
    return false;
  }
}

function webAddress(src: string | null): string | undefined {
  if (src === null) return undefined;
  try {
    const url = new URL(src, GITHUB);
    return url.protocol === "https:" || url.protocol === "http:" ? url.href : undefined;
  } catch {
    return undefined;
  }
}

function link(href: string, text: string): HTMLAnchorElement {
  const a = document.createElement("a");
  a.setAttribute("href", href);
  a.textContent = text;
  return a;
}

/** Stands in for something that cannot show: a link to it, or only its words when it is inside a link already. */
function replaceWithLink(node: Element, href: string | undefined, text: string) {
  if (href === undefined || node.closest("a") !== null) node.replaceWith(document.createTextNode(text));
  else node.replaceWith(link(href, text));
}

function finish(root: DocumentFragment) {
  for (const extra of root.querySelectorAll(".zeroclipboard-container, .anchor")) extra.remove();
  for (const img of root.querySelectorAll("img")) {
    const src = img.getAttribute("src") ?? "";
    const alt = img.getAttribute("alt") ?? "";
    img.removeAttribute("src");
    if (isGithubImage(src)) {
      img.setAttribute("data-gh-src", new URL(src).href);
      img.setAttribute("loading", "lazy");
    } else {
      replaceWithLink(img, webAddress(src), alt || "Image");
    }
  }
  for (const media of root.querySelectorAll("video")) replaceWithLink(media, webAddress(media.getAttribute("src")), "Video");
  for (const input of root.querySelectorAll("input")) {
    if (input.getAttribute("type") !== "checkbox") {
      input.remove();
      continue;
    }
    const box = document.createElement("span");
    const checked = input.hasAttribute("checked");
    box.className = checked ? "gh-task gh-task-on" : "gh-task";
    box.setAttribute("role", "checkbox");
    box.setAttribute("aria-checked", String(checked));
    box.setAttribute("aria-disabled", "true");
    input.replaceWith(box);
  }
  for (const a of root.querySelectorAll("a[href]")) {
    const href = a.getAttribute("href")!;
    // GitHub's own relative links point into github.com; in-page anchors stay as they are.
    if (!href.startsWith("#")) {
      const absolute = webAddress(href);
      if (absolute === undefined) a.removeAttribute("href");
      else a.setAttribute("href", absolute);
    }
    a.setAttribute("target", "_blank");
    a.setAttribute("rel", "noreferrer");
  }
}

/**
 * GitHub's rendered HTML made safe for the window: no scripts, handlers or styles, links that open
 * outside, task lists as read-only boxes, and images held back (`data-gh-src`) until the core fetches them.
 */
export function sanitizeGithubHtml(html: string): string {
  const fragment = purify.sanitize(html, options);
  if (fragment === null) return "";
  finish(fragment);
  const box = document.createElement("div");
  box.append(fragment);
  return box.innerHTML;
}
