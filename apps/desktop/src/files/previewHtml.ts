import createDOMPurify from "dompurify";
import { Marked, Renderer, type Token, type Tokens, type TokensList } from "marked";
import { isElsewhere, linkedFile, namedPage } from "../chat/links";
import { markLink, renderCode } from "../chat/Markdown";
import { getOrMake } from "../state/collections";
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

/** From this many characters on a piece ends before the next heading, and from `MOST` on before the next block. */
const ENOUGH = 4_000;
const MOST = 8_000;

const TAG = /<(\/?)([a-z][\w-]*)(?:"[^"]*"|'[^']*'|[^'">])*>/gi;

/** A few screens of a file at most, unless a single block or element of its own is longer. */
export interface Piece {
  /** The same for a piece that reads the same, as long as the file's link addresses do. */
  key: string;
  /** Whether other link addresses in the file can change it. */
  hasLinks: boolean;
  /** Its list goes on in the next piece. */
  goesOn: boolean;
  /** About how high it is, for the scrollbar until it is first on screen. */
  height: number;
  /**
   * HTML that is safe to show. What it links to and shows from the file's folder, and where each picture
   * is, stands in `data-page` and `data-picture`: neither leads anywhere yet.
   */
  html(): string;
}

/** For each block the last one that stands in the same HTML element of the file's own, such as a `<details>`. */
function heldUntil(tokens: Token[]): number[] {
  const until = tokens.map((_, i) => i);
  const open: { name: string; at: number }[] = [];
  for (const [at, token] of tokens.entries()) {
    if (token.type !== "html") continue;
    for (const [, end, written] of token.raw.replace(/<!--[^]*?-->/g, "").matchAll(TAG)) {
      const name = written!.toLowerCase();
      const from = end ? open.findLastIndex((one) => one.name === name) : -1;
      if (!end) open.push({ name, at });
      if (from === -1) continue;
      until[open[from]!.at] = at;
      open.length = from;
    }
  }
  return until;
}

/** A long list as several that go on from one another. */
function listParts(list: Tokens.List): Tokens.List[] {
  const parts: Tokens.List[] = [];
  let items: Tokens.ListItem[] = [];
  let size = 0;
  let before = 0;
  const cut = () => {
    const start = list.start === "" ? "" : list.start + before;
    parts.push({ ...list, start, items, raw: items.map(({ raw }) => raw).join("") });
    before += items.length;
    items = [];
    size = 0;
  };
  for (const item of list.items) {
    if (size >= MOST) cut();
    items.push(item);
    size += item.raw.length;
  }
  cut();
  return parts;
}

function heightOf({ type, raw }: Token): number {
  if (type === "space" || type === "def") return 0;
  const lines = raw.trimEnd().split("\n");
  if (type === "paragraph" || type === "blockquote") return Math.ceil(raw.length / 130) * 22 + 12;
  if (type === "table") return lines.length * 34;
  return lines.reduce((sum, line) => sum + Math.max(1, type === "code" ? 1 : Math.ceil(line.length / 130)), 0) * 22 + 24;
}

const firstLine = (raw: string) => raw.split("\n", 1)[0]!;

/**
 * A Markdown file in pieces to show one under the other, and the addresses its `[names]` lead to. What reads as a piece
 * with one of the `shown` keys is a piece again, or a change would move the end of every piece after it.
 */
export function previewPieces(text: string, shown: string[] = []): { pieces: Piece[]; links: string } {
  const front = FRONT_MATTER.exec(text);
  const settings = front?.[1]?.trimEnd() ?? "";
  // Only the blocks are read at once, which takes a tenth of the time; the words in them wait for their piece.
  const lexer = new md.Lexer(md.defaults);
  const tokens: Token[] = lexer.blockTokens(text.slice(front?.[0].length ?? 0).replace(/\r\n?/g, "\n"), lexer.tokens);
  const { links } = lexer.tokens;
  const words = new Map(lexer.inlineQueue.map(({ src, tokens }) => [tokens, src]));
  const read = (part: unknown): void => {
    if (Array.isArray(part)) return part.forEach(read);
    const { tokens, items, header, rows } = part as Partial<Tokens.List & Tokens.Table & { tokens: Token[] }>;
    const src = tokens && words.get(tokens);
    if (src !== undefined) {
      words.delete(tokens!);
      lexer.inlineTokens(src, tokens);
    } else for (const inside of [tokens, items, header, rows]) if (inside) read(inside);
  };

  const pieces: Piece[] = [];
  let own: Token[] = [];
  let size = 0;
  const cut = (goesOn = false) => {
    if (own.every(({ type }) => type === "space" || type === "def")) return;
    const blocks = own;
    const { start = "", loose = false } = blocks.find(({ type }) => type !== "space" && type !== "def") as Partial<Tokens.List>;
    const raw = blocks.map((token) => token.raw).join("");
    pieces.push({
      key: `${start} ${loose} ${goesOn} ${raw}`,
      hasLinks: raw.includes("["),
      goesOn,
      height: blocks.reduce((sum, token) => sum + heightOf(token), 0),
      html() {
        // Left on by an `<a>` that is never closed, in this piece or another.
        lexer.state.inLink = lexer.state.inRawBlock = false;
        read(blocks);
        return purify.sanitize(md.parser(Object.assign([...blocks], { links }) as TokensList), options);
      },
    });
    own = [];
    size = 0;
  };
  if (settings !== "") {
    own.push({ type: "code", raw: front![0], text: settings, lang: "yaml", codeBlockStyle: "indented" } as Tokens.Code);
    cut();
  }
  const until = heldUntil(tokens);
  const known = new Map<string, string[]>();
  for (const key of shown) {
    const raw = key.replace(/^\S* \S+ \S+ /, "");
    // A short one may well take in what follows it.
    if (raw.length >= ENOUGH) getOrMake(known, firstLine(raw), () => []).push(raw);
  }
  /** How many blocks from `i` on are such a piece. */
  const sameFrom = (i: number) => {
    for (const raw of known.get(firstLine(tokens[i]!.raw)) ?? []) {
      let at = 0;
      let end = i;
      while (at < raw.length && end < tokens.length && raw.startsWith(tokens[end]!.raw, at)) at += tokens[end++]!.raw.length;
      if (at === raw.length && until.slice(i, end).every((last) => last < end)) return end - i;
    }
    return 0;
  };
  let held = -1;
  for (let i = 0; i < tokens.length; i++) {
    const token = tokens[i]!;
    const isFree = i > held && token.type !== "space" && token.type !== "def";
    const same = isFree ? sameFrom(i) : 0;
    if (same > 0) {
      cut();
      own = tokens.slice(i, i + same);
      cut();
      i += same - 1;
      continue;
    }
    held = Math.max(held, until[i]!);
    if (isFree && size >= (token.type === "heading" ? ENOUGH : MOST)) cut();
    if (isFree && token.type === "list" && token.raw.length > MOST) {
      cut();
      for (const [at, part] of listParts(token as Tokens.List).entries()) {
        if (at > 0) cut(true);
        own.push(part);
        size = part.raw.length;
      }
      continue;
    }
    own.push(token);
    size += token.raw.length;
  }
  cut();
  return { pieces, links: JSON.stringify(links) };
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
