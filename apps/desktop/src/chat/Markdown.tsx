import createDOMPurify from "dompurify";
import { Marked, Renderer, type Token, type Tokens, type TokensList } from "marked";
import { type Accessor, createEffect, createMemo, createSignal, For, Match, on, onCleanup, type Setter, Switch } from "solid-js";
import { CodeBlock, codeBlockHtml, copyText, finishCodeBlocks } from "./CodeBlock";
import { namedFile } from "../files/names";
import { createGrowingLexer } from "./growing";
import { leadsToFile, linkedFile, linkedPage, namedPage } from "./links";
import { type OpenUrl, useLocalPages, useOpenUrl } from "./linksContext";
import "./Markdown.css";

const renderer = new Renderer();
renderer.code = renderCode;
// Images in model output would load from anywhere; they show as links instead.
renderer.image = ({ href, text }: Tokens.Image) => `<a href="${escapeAttr(href)}">${escapeText(text || href)}</a>`;

// A single newline is a line break, as in chat apps: replies written one item per line stay that way.
const md = new Marked({ gfm: true, breaks: true, renderer });

// An instance of its own, so its hook changes no other sanitising in the app.
const purify = createDOMPurify(window);
purify.addHook("beforeSanitizeAttributes", (node) => {
  const href = node.tagName === "A" ? node.getAttribute("href") : null;
  if (href === null || !(leadsToFile(href) || namedFile(linkedFile(href)))) return;
  node.setAttribute("data-page", href);
  node.removeAttribute("href");
});
purify.addHook("afterSanitizeAttributes", (node) => {
  if (node.tagName === "A" && node.hasAttribute("href")) markLink(node);
});

/** A code block as HTML for the sanitiser; `finishCodeBlocks` does the rest once it is in the page. */
export function renderCode({ text, lang, raw, codeBlockStyle }: Tokens.Code) {
  return codeBlockHtml(text, lang || undefined, isClosed(raw, codeBlockStyle));
}

export function markLink(link: Element) {
  link.setAttribute("target", "_blank");
  link.setAttribute("rel", "noreferrer");
}

const purifyOptions = {
  FORBID_TAGS: ["img", "style", "form", "input", "button", "textarea", "select", "video", "audio", "picture", "svg", "math"],
  FORBID_ATTR: ["style", "id"],
};

function escapeText(text: string) {
  return text.replace(/[&<>]/g, (c) => `&#${c.charCodeAt(0)};`);
}

function escapeAttr(text: string) {
  return text.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
}

/** An unclosed fence is still streaming; it is highlighted once it closes. */
function isClosed(raw: string, style: Tokens.Code["codeBlockStyle"]) {
  return style === "indented" || /\n\s*(```|~~~)\s*$/.test(raw);
}

type Code = { code: string; closed: boolean };
type Block =
  | { kind: "code"; lang?: string; now: Accessor<Code>; set: Setter<Code> }
  | { kind: "html"; element: HTMLElement; parts?: Parts };

/** A list's items or a table's rows, and the element they are in, for the next ones to go into. */
type Parts = { tokens: readonly unknown[]; holder: Element };

const partsOf = (token: Token): readonly unknown[] | undefined =>
  token.type === "list" ? (token as Tokens.List).items : token.type === "table" ? (token as Tokens.Table).rows : undefined;

/** HTML of the text's own can be left open in one item and reach into the next, so those are only made together. */
function holdsHtml(part: unknown): boolean {
  if (Array.isArray(part)) return part.some(holdsHtml);
  const { type, tokens, items, header, rows } = part as Partial<Tokens.List & Tokens.Table & { tokens: Token[] }>;
  return (type as string) === "html" || [tokens, items, header, rows].some((inside) => Array.isArray(inside) && holdsHtml(inside));
}

function elementOf(token: Token, links: TokensList["links"]): HTMLElement {
  const element = document.createElement("div");
  element.className = "md-block";
  element.innerHTML = purify.sanitize(md.parser(Object.assign([token], { links }) as TokensList), purifyOptions);
  finishCodeBlocks(element);
  return element;
}

function holderOf(token: Token, element: HTMLElement): Element | undefined {
  const holder = token.type === "table" ? element.querySelector(":scope > table > tbody") : element.firstElementChild;
  return holder?.children.length === partsOf(token)?.length ? (holder ?? undefined) : undefined;
}

/** Makes a list or a table into `token`, which it is the start of; false when it has to be made anew. */
function growParts(block: Block & { kind: "html" }, token: Token, links: TokensList["links"]): boolean {
  const { parts } = block;
  const now = partsOf(token);
  if (parts === undefined || now === undefined) return false;
  let same = 0;
  while (same < now.length && now[same] === parts.tokens[same]) same++;
  const fresh = now.slice(same);
  if (same === 0 || fresh.length === 0 || holdsHtml(fresh)) return false;
  const made = elementOf({ ...token, [token.type === "list" ? "items" : "rows"]: fresh } as Token, links);
  const from = holderOf({ ...token, [token.type === "list" ? "items" : "rows"]: fresh } as Token, made);
  if (from === undefined) return false;
  const last = parts.holder.children[same - 1]!;
  while (last.nextSibling !== null) last.nextSibling.remove();
  if (from.firstChild instanceof Element) parts.holder.append("\n");
  parts.holder.append(...from.childNodes);
  parts.tokens = now;
  return true;
}

function toBlock(token: Token, links: TokensList["links"]): Block {
  if (token.type === "code") {
    const code = token as Tokens.Code;
    const [now, set] = createSignal(codeOf(code), { equals: (a, b) => a.code === b.code && a.closed === b.closed });
    return { kind: "code", lang: code.lang || undefined, now, set };
  }
  const element = elementOf(token, links);
  const tokens = partsOf(token);
  const holder = tokens === undefined || holdsHtml(token) ? undefined : holderOf(token, element);
  return { kind: "html", element, parts: tokens && holder && { tokens, holder } };
}

const codeOf = ({ text, raw, codeBlockStyle }: Tokens.Code): Code => ({ code: text, closed: isClosed(raw, codeBlockStyle) });

/** Takes the block that ended the text on to what it has grown to; false when that takes a new one. */
function grow(block: Block, token: Token, links: TokensList["links"]): boolean {
  if (block.kind === "html") return growParts(block, token, links);
  if (token.type !== "code" || (token.lang || undefined) !== block.lang) return false;
  block.set(codeOf(token as Tokens.Code));
  return true;
}

/** The links and inline code under `root` that name a local page or a file and do not lead to it yet. */
function pageNames(root: HTMLElement): { element: HTMLElement; path: string }[] {
  return [...root.querySelectorAll<HTMLElement>("a[data-page]:not([href]), code")].flatMap((element) => {
    if (element.tagName === "CODE" && (element.closest("a, pre") ?? element.querySelector("a")) !== null) return [];
    const isLink = element.tagName === "A";
    const text = isLink ? linkedFile(element.dataset.page!) : (element.textContent ?? "");
    const page = isLink ? linkedPage(element.dataset.page!) : namedPage(text);
    const path = page ?? (namedFile(text) && text);
    return path === undefined ? [] : [{ element, path }];
  });
}

export function linkTo(address: string, element: HTMLElement) {
  let link = element;
  if (element.tagName !== "A") {
    link = document.createElement("a");
    element.replaceWith(link);
    link.append(element);
  }
  link.setAttribute("href", address);
  markLink(link);
}

/** A click in rendered Markdown, on a link or on a code block's Copy. */
export function followClick(event: MouseEvent, openUrl: OpenUrl) {
  const target = event.target as Element;
  const link = target.closest("a");
  if (link !== null) {
    event.preventDefault();
    if (event.type === "click") openUrl(link.getAttribute("href"), { outside: event.ctrlKey });
    return;
  }
  const button = target.closest<HTMLButtonElement>("button[data-copy]");
  const code = button?.closest(".code-block")?.querySelector("pre");
  if (button && code) void copyText(code.textContent ?? "", button);
}

/**
 * Renders `text` block by block, keeping each finished block's DOM: while a reply streams, only its
 * last block changes, and of a list or a table only the last items or rows. In a chat's message, once it is `done`, the local
 * pages and files it names become links.
 */
export function Markdown(props: { text: string; done?: boolean }) {
  let root!: HTMLDivElement;
  const lex = createGrowingLexer(md);
  let shown: { token: Token; block: Block }[] = [];
  let links = "{}";

  const blocks = createMemo(() => {
    const tokens = lex(props.text);
    const before = links;
    links = JSON.stringify(tokens.links);
    // A new address turns `[names]` in finished blocks into links.
    const stays = ({ type, raw }: Token) => links === before || type === "code" || !raw.includes("[");
    const drawn = tokens.filter((token) => token.type !== "space" && token.type !== "def");
    let same = 0;
    while (same < drawn.length && drawn[same] === shown[same]?.token) same++;
    const left = shown.slice(same);
    const next = shown.slice(0, same);
    for (const token of drawn.slice(same)) {
      const at = !stays(token) ? -1 : left.findIndex((one) => one.token.raw === token.raw && one.token.type === token.type);
      const last = left.at(-1);
      let block = at === -1 ? undefined : left.splice(at, 1)[0]!.block;
      if (block === undefined && last !== undefined && next.length === shown.length - 1 && grow(last.block, token, tokens.links)) {
        block = last.block;
        left.pop();
      }
      next.push({ token, block: block ?? toBlock(token, tokens.links) });
    }
    shown = next;
    return next.map(({ block }) => block);
  });

  const findPages = useLocalPages();
  /** The address of each path asked about; null until it is known, and when there is no such page. */
  const found = new Map<string, string | null>();
  let gone = false;
  onCleanup(() => (gone = true));
  const linkFound = (names: ReturnType<typeof pageNames>) => {
    for (const { element, path } of names) {
      const address = found.get(path);
      if (address) linkTo(address, element);
    }
  };
  createEffect(
    on([() => props.done, blocks], ([done]) => {
      if (!done) return;
      const names = pageNames(root);
      linkFound(names);
      const asked = [...new Set(names.map(({ path }) => path))].filter((path) => !found.has(path));
      if (asked.length === 0) return;
      for (const path of asked) found.set(path, null);
      void findPages(asked).then((addresses) => {
        if (gone) return;
        asked.forEach((path, i) => found.set(path, addresses[i] ?? null));
        linkFound(pageNames(root));
      });
    }),
  );

  const openUrl = useOpenUrl();
  const onClick = (event: MouseEvent) => followClick(event, openUrl);

  return (
    <div class="md" ref={root} onClick={onClick} onAuxClick={onClick}>
      <For each={blocks()}>
        {(block) => (
          <Switch>
            <Match when={block.kind === "code" && block}>
              {(code) => <CodeBlock code={code().now().code} lang={code().lang} closed={code().now().closed} />}
            </Match>
            <Match when={block.kind === "html" && block}>{(html) => html().element}</Match>
          </Switch>
        )}
      </For>
    </div>
  );
}
