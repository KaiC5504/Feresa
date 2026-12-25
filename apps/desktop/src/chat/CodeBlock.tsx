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

/** Names that a capital first letter does not make. */
const names: Record<string, string> = {
  bat: "Command Prompt",
  batch: "Command Prompt",
  cmd: "Command Prompt",
  console: "Terminal",
  cpp: "C++",
  csharp: "C#",
  css: "CSS",
  html: "HTML",
  ini: "INI",
  javascript: "JavaScript",
  json: "JSON",
  jsx: "JSX",
  powershell: "PowerShell",
  sh: "Terminal",
  shell: "Terminal",
  sql: "SQL",
  svg: "SVG",
  toml: "TOML",
  tsx: "TSX",
  typescript: "TypeScript",
  xml: "XML",
  yaml: "YAML",
  zsh: "Zsh",
};

const shells = new Set(["bash", "bat", "batch", "cmd", "powershell"]);

/** What the block's head says for a fence's `lang`, and whether it holds commands. */
function named(lang: string | undefined) {
  if (!lang) return { name: "", usual: "", shell: false };
  const given = lang.toLowerCase();
  const usual = aliases[given] ?? given;
  const name = names[given] ?? names[usual] ?? (usual in loaders ? usual[0]!.toUpperCase() + usual.slice(1) : lang);
  return { name, usual, shell: shells.has(usual) };
}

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

const PROMPT = /^\s*(?:\$|PS [^>]*>|[A-Za-z]:\\[^>]*>)\s+/;

/** The quote `line` leaves open, given the one it starts in. */
function openQuote(line: string, quote: string, escapes: string) {
  for (let i = 0; i < line.length; i++) {
    const c = line[i]!;
    if (c === escapes && quote !== "'") i++;
    else if (quote !== "") quote = c === quote ? "" : quote;
    else if (c === "'" || c === '"') quote = c;
    else if (c === "#" && (i === 0 || /\s/.test(line[i - 1]!))) break;
  }
  return quote;
}

/** What ends the text that starts under `line`: a heredoc's word or PowerShell's closing mark. */
function textEnd(line: string, shell: string) {
  if (shell === "powershell") {
    const mark = /@(['"])\s*$/.exec(line);
    return mark ? `${mark[1]}@` : undefined;
  }
  return /(?<!<)<<-?\s*(['"]?)(\w+)\1/.exec(line)?.[2];
}

/**
 * The program of each command stands out and comments step back. highlight.js marks the flags instead,
 * and half of a name like `git-filter-repo`.
 */
function commands(code: string, shell: string) {
  const goesOn = shell === "powershell" ? "`" : shell === "bash" ? "\\" : "^";
  const lines = code.split("\n");
  // With prompts in it, a line without one is what a command printed.
  const prompts = lines.some((line) => PROMPT.test(line));
  let quote = "";
  let end: string | undefined;
  let more = false;
  return lines
    .map((line) => {
      if (end !== undefined) {
        if (line.trim().startsWith(end)) end = undefined;
        return escape(line);
      }
      const prompt = PROMPT.exec(line)?.[0] ?? "";
      const inside = more || quote !== "";
      if (prompts && prompt === "" && !inside) return escape(line);
      const [, indent, first, rest] = /^(\s*)(\S*)(.*)$/.exec(line.slice(prompt.length))!;
      if (!inside && first!.startsWith("#")) {
        return `${escape(prompt) + indent}<span class="hljs-comment">${escape(first! + rest)}</span>`;
      }
      end = quote === "" ? textEnd(line, shell) : undefined;
      if (end === undefined) quote = openQuote(line, quote, goesOn);
      more = quote === "" && line.endsWith(goesOn);
      const [, args, note] = /^(.*?)(\s#\s[^"']*)?$/.exec(rest!)!;
      const program = !inside && /^[\w.~/\\:-]+$/.test(first!);
      const start = program ? `<span class="hljs-keyword">${escape(first!)}</span>` : escape(first!);
      return `${escape(prompt) + indent}${start}${escape(args!)}${note ? `<span class="hljs-comment">${escape(note)}</span>` : ""}`;
    })
    .join("\n");
}

async function coloured(code: string, lang: string) {
  const { shell, usual } = named(lang);
  return shell ? commands(code, usual) : highlight(code, lang);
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
  const { name, shell } = named(lang);
  const label = `<span class="code-lang">${escape(name)}</span>`;
  const highlightAs = lang && closed ? ` data-lang="${escape(lang)}"` : "";
  return `<div class="code-block"${highlightAs}${shell ? " data-shell" : ""}><div class="code-head">${label}</div><pre class="code-pre"><code>${escape(code)}</code></pre></div>`;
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
    void coloured(code.textContent ?? "", block.dataset.lang!).then((out) => {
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
      void coloured(code, lang).then((out) => {
        if (current && out !== undefined) setHtml(out);
      });
    }),
  );
  onCleanup(() => clearTimeout(timers.get(button)));

  return (
    <div class="code-block" data-shell={named(props.lang).shell ? "" : undefined}>
      <div class="code-head">
        <span class="code-lang">{named(props.lang).name}</span>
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
