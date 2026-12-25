import type { HLJSApi, LanguageFn } from "highlight.js";
import { createEffect, createRenderEffect, createSignal, on, onCleanup, Show } from "solid-js";
import "./CodeBlock.css";

type Loader = () => Promise<{ default: LanguageFn }>;

const loaders: Record<string, Loader> = {
  bash: () => import("highlight.js/lib/languages/bash"),
  c: () => import("highlight.js/lib/languages/c"),
  cpp: () => import("highlight.js/lib/languages/cpp"),
  csharp: () => import("highlight.js/lib/languages/csharp"),
  css: () => import("highlight.js/lib/languages/css"),
  diff: () => import("highlight.js/lib/languages/diff"),
  dockerfile: () => import("highlight.js/lib/languages/dockerfile"),
  go: () => import("highlight.js/lib/languages/go"),
  ini: () => import("highlight.js/lib/languages/ini"),
  java: () => import("highlight.js/lib/languages/java"),
  javascript: () => import("highlight.js/lib/languages/javascript"),
  json: () => import("highlight.js/lib/languages/json"),
  kotlin: () => import("highlight.js/lib/languages/kotlin"),
  markdown: () => import("highlight.js/lib/languages/markdown"),
  powershell: () => import("highlight.js/lib/languages/powershell"),
  python: () => import("highlight.js/lib/languages/python"),
  ruby: () => import("highlight.js/lib/languages/ruby"),
  rust: () => import("highlight.js/lib/languages/rust"),
  sql: () => import("highlight.js/lib/languages/sql"),
  swift: () => import("highlight.js/lib/languages/swift"),
  typescript: () => import("highlight.js/lib/languages/typescript"),
  xml: () => import("highlight.js/lib/languages/xml"),
  yaml: () => import("highlight.js/lib/languages/yaml"),
};

const aliases: Record<string, string> = {
  sh: "bash",
  shell: "bash",
  zsh: "bash",
  console: "bash",
  "c++": "cpp",
  cc: "cpp",
  h: "c",
  hpp: "cpp",
  cs: "csharp",
  "c#": "csharp",
  docker: "dockerfile",
  golang: "go",
  toml: "ini",
  js: "javascript",
  jsx: "javascript",
  mjs: "javascript",
  kt: "kotlin",
  md: "markdown",
  ps1: "powershell",
  pwsh: "powershell",
  py: "python",
  rb: "ruby",
  rs: "rust",
  ts: "typescript",
  tsx: "typescript",
  html: "xml",
  svg: "xml",
  yml: "yaml",
};

let core: Promise<HLJSApi> | undefined;
const loaded = new Map<string, Promise<void>>();

/** Highlighted HTML for `code`, loading the language the first time it is asked for; undefined when unknown. */
export async function highlight(code: string, lang: string): Promise<string | undefined> {
  const name = aliases[lang.toLowerCase()] ?? lang.toLowerCase();
  const loader = loaders[name];
  if (loader === undefined) return undefined;
  core ??= import("highlight.js/lib/core").then((m) => m.default);
  const hljs = await core;
  let ready = loaded.get(name);
  if (ready === undefined) {
    ready = loader().then((m) => hljs.registerLanguage(name, m.default));
    loaded.set(name, ready);
  }
  await ready;
  return hljs.highlight(code, { language: name, ignoreIllegals: true }).value;
}

const timers = new WeakMap<HTMLButtonElement, ReturnType<typeof setTimeout>>();

export async function copyText(text: string, button: HTMLButtonElement) {
  let copied = false;
  try {
    if (navigator.clipboard !== undefined) {
      await navigator.clipboard.writeText(text);
      copied = true;
    }
  } catch {}
  const label = button.querySelector(".code-copy-label") ?? button;
  label.textContent = copied ? "Copied" : "Could not copy";
  clearTimeout(timers.get(button));
  timers.set(
    button,
    setTimeout(() => {
      label.textContent = "Copy";
    }, 1200),
  );
}

function escape(text: string) {
  return text.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
}

/**
 * The same block as `CodeBlock`, as HTML, for code inside lists and quotes. It goes through the
 * sanitiser without its copy button; `finishCodeBlocks` adds that and the highlighting afterwards.
 */
export function codeBlockHtml(code: string, lang: string | undefined, closed: boolean) {
  const label = `<span class="code-lang">${lang ? escape(lang) : ""}</span>`;
  const highlightAs = lang && closed ? ` data-lang="${escape(lang)}"` : "";
  return `<div class="code-block"${highlightAs}><div class="code-head">${label}</div><pre class="code-pre"><code>${escape(code)}</code></pre></div>`;
}

/** Gives each sanitised code block under `root` its copy button and, once loaded, its highlighting. */
export function finishCodeBlocks(root: HTMLElement) {
  for (const head of root.querySelectorAll<HTMLElement>(".code-block > .code-head")) {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "code-copy";
    button.dataset.copy = "";
    const label = document.createElement("span");
    label.className = "code-copy-label";
    label.textContent = "Copy";
    button.append(label);
    head.append(button);
  }
  for (const block of root.querySelectorAll<HTMLElement>(".code-block[data-lang]")) {
    const code = block.querySelector("pre > code");
    if (code === null) continue;
    void highlight(code.textContent ?? "", block.dataset.lang!).then((out) => {
      if (out === undefined) return;
      code.innerHTML = out;
      code.classList.add("hljs");
    });
  }
}

/** Code that is still coming in: what is added goes after the text there is, which the browser need not lay out again. */
function PlainCode(props: { code: string }) {
  const text = document.createTextNode("");
  createRenderEffect((shown: string) => {
    const { code } = props;
    if (code.startsWith(shown)) text.appendData(code.slice(shown.length));
    else text.data = code;
    return code;
  }, "");
  return <code>{text}</code>;
}

export function CodeBlock(props: { code: string; lang?: string; closed: boolean }) {
  const [html, setHtml] = createSignal<string>();
  let button!: HTMLButtonElement;

  createEffect(
    on([() => props.code, () => props.lang, () => props.closed], ([code, lang, closed]) => {
      setHtml(undefined);
      if (!closed || lang === undefined) return;
      let current = true;
      onCleanup(() => {
        current = false;
      });
      void highlight(code, lang).then((out) => {
        if (current && out !== undefined) setHtml(out);
      });
    }),
  );
  onCleanup(() => clearTimeout(timers.get(button)));

  return (
    <div class="code-block">
      <div class="code-head">
        <span class="code-lang">{props.lang ?? ""}</span>
        <button ref={button} type="button" class="code-copy" onClick={() => void copyText(props.code, button)}>
          <span class="code-copy-label">Copy</span>
        </button>
      </div>
      <pre class="code-pre">
        <Show when={html()} fallback={<PlainCode code={props.code} />}>
          {(out) => <code class="hljs" innerHTML={out()} />}
        </Show>
      </pre>
    </div>
  );
}
