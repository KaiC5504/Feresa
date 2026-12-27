import createDOMPurify from "dompurify";
import { Marked, Renderer, type Tokens } from "marked";
import { isElsewhere, linkedFile, namedPage } from "../chat/links";
import { markLink, renderCode } from "../chat/Markdown";
import { isMarkdown } from "./names";

const renderer = new Renderer();
renderer.code = renderCode;
renderer.checkbox = ({ checked }: Tokens.Checkbox) =>
  `<span class="md-check${checked ? " md-checked" : ""}" role="img" aria-label="${checked ? "Done" : "Not done"}"></span>`;

// The lines of a file are often wrapped by hand, so unlike in a chat a single newline is only a space.
const md = new Marked({ gfm: true, renderer });

const OUTSIDE = /^\s*(#|https?:|mailto:)/i;

const purify = createDOMPurify(window);
purify.addHook("beforeSanitizeAttributes", (node) => {
  if (node.tagName === "A" && node.id !== "" && !node.hasAttribute("name")) node.setAttribute("name", node.id);
  const name = { A: "href", IMG: "src" }[node.tagName];
  const address = name && node.getAttribute(name);
  if (!name || !address || (name === "href" && OUTSIDE.test(address))) return;
  node.setAttribute(name === "src" ? "data-picture" : "data-page", address);
  node.removeAttribute(name);
});
purify.addHook("afterSanitizeAttributes", (node) => {
  if (node.tagName === "A" && node.hasAttribute("href") && !node.getAttribute("href")!.startsWith("#")) markLink(node);
});
// The app's own classes, roles and marks would let a file draw over it, or make it think a dialog is open.
const CLASSES = /^(code-(block|head|lang|pre)|md-check(ed)?)$/;
const MARKS = new Set(["data-lang", "data-shell", "data-page", "data-picture"]);
purify.addHook("uponSanitizeAttribute", (_, attribute) => {
  const { attrName, attrValue } = attribute;
  if (attrName === "class") attribute.attrValue = attrValue.split(/\s+/).filter((name) => CLASSES.test(name)).join(" ");
  else if (attrName === "role") attribute.keepAttr = attrValue === "img";
  else if (attrName.startsWith("data-")) attribute.keepAttr = MARKS.has(attrName);
});
const options = {
  FORBID_TAGS: ["dialog", "map", "area", "style", "form", "input", "button", "textarea", "select", "video", "audio", "picture", "source", "svg", "math"],
  FORBID_ATTR: ["style", "id", "srcset", "background", "popover", "popovertarget", "tabindex"],
};

/** Settings between two `---` lines that open a file, as documentation tools and skills have them; not a mere line across. */
const FRONT_MATTER = /^\uFEFF?---[ \t]*\n(?=["'\w][^\n]*:)([^]*?\n)---[ \t]*(?:\n|$)/;

/**
 * A Markdown file as HTML that is safe to show. What it links to and shows from its own folder, and
 * where each picture is, stands in `data-page` and `data-picture`: neither leads anywhere yet.
 */
export function previewHtml(text: string): string {
  const front = FRONT_MATTER.exec(text);
  const settings = front?.[1]?.trimEnd() ?? "";
  const head = settings === "" ? "" : renderCode({ type: "code", raw: "```\n```", text: settings, lang: "yaml" });
  return purify.sanitize(head + (md.parse(text.slice(front?.[0].length ?? 0)) as string), options);
}

/**
 * The path, from the session's folder, that `link` in the file at `file` stands for, with its line or heading;
 * undefined for a site and for what is outside the folder. A leading `/` is the folder itself, as on GitHub.
 */
export function pathFrom(file: string, link: string): string | undefined {
  if (isElsewhere(link)) return undefined;
  const [, written, place = ""] = /^\s*([^?#]*)(?:\?[^#]*)?(#.+?)?#?\s*$/.exec(link) ?? [];
  if (!written) return undefined;
  const path = linkedFile(written);
  const parts = /^[\\/]/.test(path) ? [] : file.split("/").slice(0, -1);
  for (const part of path.split(/[\\/]/)) {
    if (part === "" || part === ".") continue;
    if (part !== "..") parts.push(part);
    else if (parts.pop() === undefined) return undefined;
  }
  if (parts.length === 0) return undefined;
  const found = parts.join("/");
  if (isMarkdown(found)) return found + linkedFile(place);
  return /^#L\d/.test(place) || namedPage(found) !== undefined ? found + place : found;
}

/** Where a link such as `#getting-started` leads under `root`: a heading by GitHub's name for it, or an anchor. */
export function placeNamed(root: HTMLElement, name: string): Element | undefined {
  const times = new Map<string, number>();
  for (const heading of root.querySelectorAll("h1, h2, h3, h4, h5, h6")) {
    const plain = (heading.textContent ?? "").trim().toLowerCase();
    const own = plain.replace(/[^\p{L}\p{M}\p{N}\p{Pc} -]/gu, "").replaceAll(" ", "-");
    const before = times.get(own) ?? 0;
    times.set(own, before + 1);
    if ((before === 0 ? own : `${own}-${before}`) === name.toLowerCase()) return heading;
  }
  return [...root.querySelectorAll("a[name]")].find((anchor) => anchor.getAttribute("name") === name);
}
