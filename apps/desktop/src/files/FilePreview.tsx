import { createEffect, createSignal, on, onCleanup, onMount, Show } from "solid-js";
import { finishCodeBlocks } from "../chat/CodeBlock";
import { linkedFile } from "../chat/links";
import { useLocalPages, useOpenUrl } from "../chat/linksContext";
import { followClick, linkTo, markLink } from "../chat/Markdown";
import { type Connection, useConnection } from "../client/connection";
import { namedFile } from "./names";
import type { OpenFile } from "./openFiles";
import { PreviewFind } from "./previewFind";
import { pathFrom, placeNamed, previewHtml } from "./previewHtml";
import "./FilePreview.css";

/** Pictures from the web, asked for once while their file is open. */
const fromWeb = new WeakMap<OpenFile, Map<string, Promise<string>>>();

/** The address a site's picture is asked for at: most sites that are written with `http:` have both. */
function webAddress(src: string): string | undefined {
  const written = src.trim().replace(/^(http:)?\/\//i, "https://");
  if (!/^https:/i.test(written) || !URL.canParse(written)) return undefined;
  const url = new URL(written);
  url.hash = "";
  return url.href;
}

async function ownPicture(conn: Connection, file: OpenFile, src: string): Promise<string> {
  const path = pathFrom(file.path, src);
  if (path === undefined) throw new Error("not in the session's folder");
  const { content } = await conn.request("files.read", { session_id: file.sessionId, path });
  if (content.type === "image") return `data:${content.media_type};base64,${content.data_base64}`;
  if (content.type === "text" && /\.svg$/i.test(path)) return `data:image/svg+xml,${encodeURIComponent(content.text)}`;
  throw new Error("no picture");
}

function pictureOf(conn: Connection, file: OpenFile, src: string): Promise<string> {
  if (/^\s*data:image\//i.test(src)) return Promise.resolve(src);
  const url = webAddress(src);
  if (url === undefined) return ownPicture(conn, file, src);
  const known = fromWeb.get(file) ?? new Map<string, Promise<string>>();
  fromWeb.set(file, known);
  let asked = known.get(url);
  if (asked === undefined) {
    asked = conn.request("web.image", { url }).then((image) => `data:${image.media_type};base64,${image.data_base64}`);
    asked.catch(() => known.delete(url));
    known.set(url, asked);
  }
  return asked;
}

/** What stands in for a picture that cannot be shown: its words, as a link when it is on a site. */
function wordsFor(img: HTMLImageElement): Node {
  const src = img.dataset.picture ?? "";
  const words = document.createTextNode(img.alt || src);
  const url = webAddress(src);
  if (url === undefined || img.closest("a") !== null) return words;
  const link = document.createElement("a");
  link.href = url;
  markLink(link);
  link.append(words);
  return link;
}

const topOf = (element: Element | undefined) => element?.getBoundingClientRect().top ?? 0;

/** A Markdown file as it reads, from the text in its editor. */
export function FilePreview(props: {
  file: OpenFile;
  text: string;
  /** Opens find each time it goes up. */
  finding: number;
}) {
  const { file } = props;
  const conn = useConnection();
  const findPages = useLocalPages();
  const openUrl = useOpenUrl();
  const [finds, setFinds] = createSignal(false);
  let focusFind = () => {};
  let box!: HTMLDivElement;
  let root!: HTMLDivElement;

  createEffect(
    on(
      () => props.text,
      (text) => {
        let current = true;
        onCleanup(() => (current = false));
        root.innerHTML = previewHtml(text);
        finishCodeBlocks(root);
        for (const img of root.querySelectorAll("img")) {
          pictureOf(conn, file, img.dataset.picture ?? "").then(
            (src) => current && (img.src = src),
            () => current && img.replaceWith(wordsFor(img)),
          );
        }
        const links = [...root.querySelectorAll<HTMLElement>("a[data-page]")].flatMap((link) => {
          const path = pathFrom(file.path, link.dataset.page!);
          if (path === undefined) return [];
          // With a folder in front even a name without an ending, such as LICENSE, is taken for a file's.
          return [{ link, path: namedFile(path) === undefined ? `./${path}` : path }];
        });
        if (links.length === 0) return;
        void findPages(links.map(({ path }) => path)).then((addresses) => {
          if (current) links.forEach(({ link }, i) => addresses[i] && linkTo(addresses[i], link));
        });
      },
    ),
  );
  createEffect(
    on(
      () => props.finding,
      () => (finds() ? focusFind() : setFinds(true)),
      { defer: true },
    ),
  );
  onMount(() => {
    const was = file.readTo;
    if (was !== undefined) box.scrollTop += topOf(root.children[was.block]) - topOf(box) + was.above;
    if (file.focusNext) box.focus({ preventScroll: true });
    file.focusNext = false;
  });
  const goTo = (name: string) => {
    if (name === "" || name === "top") box.scrollTop = 0;
    else placeNamed(root, name)?.scrollIntoView({ block: "start" });
  };
  // After the place it was left at, which a link's heading goes before.
  createEffect(() => {
    const wanted = file.wanted();
    if (wanted === undefined || !("heading" in wanted)) return;
    goTo(wanted.heading);
    file.went();
  });
  // The block, not the distance: pictures come later, and the browser keeps what is on top in place as they do.
  onCleanup(() => {
    const top = topOf(box);
    const block = [...root.children].findIndex((one) => one.getBoundingClientRect().bottom > top);
    file.readTo = block === -1 ? undefined : { block, above: top - topOf(root.children[block]) };
  });

  const onClick = (event: MouseEvent) => {
    const href = (event.target as Element).closest("a")?.getAttribute("href");
    if (!href?.startsWith("#")) return followClick(event, openUrl);
    event.preventDefault();
    if (event.type !== "click") return;
    goTo(linkedFile(href.slice(1)));
  };

  return (
    <div class="file-preview">
      <div class="file-preview-page" tabindex="-1" ref={box}>
        <div class="md file-preview-text" ref={root} onClick={onClick} onAuxClick={onClick} />
        <Show when={props.text.trim() === ""}>
          <p class="file-tab-plain">This file is empty.</p>
        </Show>
      </div>
      <Show when={finds()}>
        <PreviewFind
          box={box}
          root={root}
          onReady={(focus) => (focusFind = focus)}
          onClose={() => {
            setFinds(false);
            box.focus({ preventScroll: true });
          }}
        />
      </Show>
    </div>
  );
}
