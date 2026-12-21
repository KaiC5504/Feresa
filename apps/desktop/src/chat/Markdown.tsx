import createDOMPurify from "dompurify";
import { Marked, Renderer, type Token, type Tokens, type TokensList } from "marked";
import { createMemo, For, Match, Switch } from "solid-js";
import { CodeBlock, codeBlockHtml, copyText, finishCodeBlocks } from "./CodeBlock";
import { useOpenUrl } from "./linksContext";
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
purify.addHook("afterSanitizeAttributes", (node) => {
  if (node.tagName === "A" && node.hasAttribute("href")) {
    node.setAttribute("target", "_blank");
    node.setAttribute("rel", "noreferrer");
  }
});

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

/**
 * Renders `text` block by block, keeping each finished block's DOM: while a reply streams,
 * only its last block is parsed into new nodes.
 */
export function Markdown(props: { text: string }) {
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

  const openUrl = useOpenUrl();
  const onClick = (event: MouseEvent) => {
    const target = event.target as Element;
    const link = target.closest("a");
    if (link !== null) {
      event.preventDefault();
      if (event.type === "click") openUrl(link.getAttribute("href"));
      return;
    }
    const button = target.closest<HTMLButtonElement>("button[data-copy]");
    const code = button?.closest(".code-block")?.querySelector("pre");
    if (button && code) void copyText(code.textContent ?? "", button);
  };

  return (
    <div class="md" onClick={onClick} onAuxClick={onClick}>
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
