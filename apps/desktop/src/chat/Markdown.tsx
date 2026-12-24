import createDOMPurify from "dompurify";
import { Marked, Renderer, type Token, type Tokens, type TokensList } from "marked";
import { createEffect, createMemo, For, Match, on, onCleanup, Switch } from "solid-js";
import { CodeBlock, codeBlockHtml, copyText, finishCodeBlocks } from "./CodeBlock";
import { namedFile } from "../files/names";
import { leadsToFile, linkedFile, linkedPage, namedPage } from "./links";
import { useLocalPages, useOpenUrl } from "./linksContext";
import "./Markdown.css";

const renderer = new Renderer();
renderer.code = ({ text, lang, raw, codeBlockStyle }: Tokens.Code) =>
  codeBlockHtml(text, lang || undefined, isClosed(raw, codeBlockStyle));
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

function markLink(link: Element) {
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

type Block = { kind: "code"; code: string; lang?: string; closed: boolean } | { kind: "html"; html: string };

function HtmlBlock(props: { html: string }) {
  const element = document.createElement("div");
  element.className = "md-block";
  element.innerHTML = props.html;
  finishCodeBlocks(element);
  return element;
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

function linkTo(address: string, element: HTMLElement) {
  let link = element;
  if (element.tagName !== "A") {
    link = document.createElement("a");
    element.replaceWith(link);
    link.append(element);
  }
  link.setAttribute("href", address);
  markLink(link);
}

/**
 * Renders `text` block by block, keeping each finished block's DOM: while a reply streams,
 * only its last block is parsed into new nodes. In a chat's message, once it is `done`, the local
 * pages and files it names become links.
 */
export function Markdown(props: { text: string; done?: boolean }) {
  let root!: HTMLDivElement;
  let cache = new Map<string, Block>();

  const blocks = createMemo(() => {
    const tokens = md.lexer(props.text);
    const next = new Map<string, Block>();
    const out: Block[] = [];
    for (const token of tokens) {
      if (token.type === "space" || token.type === "def") continue;
      const block = next.get(token.raw) ?? cache.get(token.raw) ?? toBlock(token, tokens);
      next.set(token.raw, block);
      out.push(block);
    }
    cache = next;
    return out;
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
  const onClick = (event: MouseEvent) => {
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
  };

  return (
    <div class="md" ref={root} onClick={onClick} onAuxClick={onClick}>
      <For each={blocks()}>
        {(block) => (
          <Switch>
            <Match when={block.kind === "code" && block}>
              {(code) => <CodeBlock code={code().code} lang={code().lang} closed={code().closed} />}
            </Match>
            <Match when={block.kind === "html" && block}>{(html) => <HtmlBlock html={html().html} />}</Match>
          </Switch>
        )}
      </For>
    </div>
  );
}

function toBlock(token: Token, all: TokensList): Block {
  if (token.type === "code") {
    const code = token as Tokens.Code;
    return { kind: "code", code: code.text, lang: code.lang || undefined, closed: isClosed(code.raw, code.codeBlockStyle) };
  }
  const one = Object.assign([token], { links: all.links }) as TokensList;
  return { kind: "html", html: purify.sanitize(md.parser(one), purifyOptions) };
}
