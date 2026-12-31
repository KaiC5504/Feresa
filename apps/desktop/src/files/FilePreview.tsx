import { createEffect, createSignal, on, onCleanup, onMount, Show } from "solid-js";
import { dataUrl } from "../chat/attachments";
import { linkedFile } from "../chat/links";
import { useLocalPages, useOpenUrl } from "../chat/linksContext";
import { followClick, linkTo, markLink } from "../chat/Markdown";
import { type Connection, useConnection } from "../client/connection";
import { getOrMake } from "../state/collections";
import { namedFile } from "./names";
import type { OpenFile } from "./openFiles";
import { createDrawing, type Drawing } from "./previewDrawing";
import { PreviewFind } from "./previewFind";
import { pathFrom, placeNamed } from "./previewHtml";
import { topOf } from "./previewPlace";
import "./FilePreview.css";

/** Each file's preview, which stays as it is while another tab or the file's text shows. */
const drawings = new WeakMap<OpenFile, Drawing>();

/** Pictures from the web, asked for once while their file is open. */
const fromWeb = new WeakMap<OpenFile, Map<string, Promise<string>>>();

/** What each picture was last asked for with: an answer from before that is out of date. */
const latest = new WeakMap<HTMLImageElement, Promise<string>>();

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
  if (content.type === "image") return dataUrl(content);
  if (content.type === "text" && /\.svg$/i.test(path)) return `data:image/svg+xml,${encodeURIComponent(content.text)}`;
  throw new Error("no picture");
}

function pictureOf(conn: Connection, file: OpenFile, src: string): Promise<string> {
  if (/^\s*data:image\//i.test(src)) return Promise.resolve(src);
  const url = webAddress(src);
  if (url === undefined) return ownPicture(conn, file, src);
  const known = fromWeb.get(file) ?? new Map<string, Promise<string>>();
  fromWeb.set(file, known);
  return getOrMake(known, url, () => {
    const asked = conn.request("web.image", { url }).then(dataUrl);
    asked.catch(() => known.delete(url));
    return asked;
  });
}

/** What stands in for a picture that cannot be shown: its words, as a link when it is on a site. */
function wordsFor(img: HTMLImageElement): ChildNode {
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
  const drawing = drawings.get(file) ?? createDrawing();
  drawings.set(file, drawing);
  const { root, lost } = drawing;

  /** Loads the pictures in `pieces` and has their links lead to the files there are, or no longer. */
  function connect(pieces: Element[]) {
    const inAll = <E extends Element>(what: string) => pieces.flatMap((piece) => [...piece.querySelectorAll<E>(what)]);
    const missing = [...lost].flatMap(([img, words]) => (pieces.some((piece) => piece.contains(words)) ? [img] : []));
    for (const img of [...inAll<HTMLImageElement>("img"), ...missing]) {
      const asked = pictureOf(conn, file, img.dataset.picture ?? "");
      latest.set(img, asked);
      asked.then(
        (src) => {
          if (latest.get(img) !== asked) return;
          if (img.src !== src) img.src = src;
          lost.get(img)?.replaceWith(img);
          lost.delete(img);
        },
        () => {
          if (lost.has(img) || latest.get(img) !== asked) return;
          const words = wordsFor(img);
          img.replaceWith(words);
          lost.set(img, words);
        },
      );
    }
    const links = inAll<HTMLElement>("a[data-page]").flatMap((link) => {
      const path = pathFrom(file.path, link.dataset.page!);
      if (path === undefined) return [];
      // With a folder in front even a name without an ending, such as LICENSE, is taken for a file's.
      return [{ link, path: namedFile(path) === undefined ? `./${path}` : path }];
    });
    if (links.length === 0) return;
    void findPages(links.map(({ path }) => path)).then((addresses) =>
      links.forEach(({ link }, i) => (addresses[i] ? linkTo(addresses[i], link) : link.removeAttribute("href"))),
    );
  }

  // Before the text is drawn anew: the place is one in the text from before.
  onMount(() => {
    const was = file.readTo;
    const block = was && (root.children[was.piece]?.children[was.block] ?? root.children[was.piece]);
    if (block) box.scrollTop += topOf(block) - topOf(box) + was.above;
    if (file.focusNext) box.focus({ preventScroll: true });
    file.focusNext = false;
  });
  createEffect(
    on(
      () => props.text,
      (text) => {
        const before = [...root.children];
        drawing.show(text, connect);
        // Pictures and files may have come or changed since.
        connect(before.filter((piece) => piece.parentNode === root));
      },
    ),
  );
  onCleanup(drawing.pause);
  createEffect(
    on(
      () => props.finding,
      () => (finds() ? focusFind() : setFinds(true)),
      { defer: true },
    ),
  );
  const goTo = (name: string) => {
    if (name === "" || name === "top") box.scrollTop = 0;
    else placeNamed(root, name)?.scrollIntoView({ block: "start" });
  };
  // After the place it was left at, which a link's heading goes before, and once all is drawn, as it can be anywhere.
  createEffect(() => {
    const wanted = file.wanted();
    if (wanted === undefined || !("heading" in wanted) || drawing.growing()) return;
    goTo(wanted.heading);
    file.went();
  });
  // The block, not the distance: pictures come later, and the browser keeps what is on top in place as they do.
  onCleanup(() => {
    const top = topOf(box);
    const under = (parent: Element) => [...parent.children].findIndex((one) => one.getBoundingClientRect().bottom > top);
    const piece = under(root);
    const element = root.children[piece];
    if (element === undefined) return void (file.readTo = undefined);
    const block = under(element);
    file.readTo = { piece, block, above: top - topOf(element.children[block] ?? element) };
  });

  const onClick = (event: MouseEvent) => {
    const href = (event.target as Element).closest("a")?.getAttribute("href");
    if (!href?.startsWith("#")) return followClick(event, openUrl);
    event.preventDefault();
    if (event.type !== "click") return;
    file.goTo({ heading: linkedFile(href.slice(1)) });
  };

  return (
    <div class="file-preview ui-grow">
      <div
        class="file-preview-page ui-grow"
        tabindex="-1"
        ref={box}
        onClick={onClick}
        onAuxClick={onClick}
        // Whoever scrolls by hand meanwhile is not taken to a heading any more.
        onWheel={() => file.went()}
        onKeyDown={() => file.went()}
      >
        {root}
        <Show when={props.text.trim() === ""}>
          <p class="file-tab-plain">This file is empty.</p>
        </Show>
      </div>
      <Show when={finds()}>
        <PreviewFind
          box={box}
          root={root}
          growing={drawing.growing()}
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
