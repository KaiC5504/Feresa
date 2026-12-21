import { createEffect, onCleanup } from "solid-js";
import { openImageViewer } from "../chat/ImageViewer";
import { openLink } from "../chat/links";
import { type Connection, useConnection } from "../client/connection";
import type { ImageInput } from "../protocol/ImageInput";
import { sanitizeGithubHtml } from "./html";

const SIGNED_HOST = "private-user-images.githubusercontent.com";

/** GitHub signs its private attachments with a `jwt` that changes on every fetch; the path alone names the file. */
export function imageKey(url: string): string {
  const parsed = new URL(url);
  return parsed.hostname === SIGNED_HOST ? `${parsed.hostname}${parsed.pathname}` : url;
}

const dataUrl = (image: ImageInput) => `data:${image.media_type};base64,${image.data_base64}`;

// Each image is fetched once per window: a page opened again shows it straight away.
const images = new Map<string, Promise<string>>();

function imageData(conn: Connection, url: string): Promise<string> {
  const key = imageKey(url);
  let data = images.get(key);
  if (data === undefined) {
    data = conn.request("github.image", { url }).then(dataUrl);
    // A refused or failed image is asked for again next time it shows.
    data.catch(() => images.delete(key));
    images.set(key, data);
  }
  return data;
}

/** Feeds the height cap in github.css: width over height. */
function setRatio(img: HTMLImageElement, width: number, height: number): boolean {
  const ratio = width / height;
  const known = Number.isFinite(ratio) && ratio > 0;
  if (known) img.style.setProperty("--gh-ratio", String(ratio));
  return known;
}

/**
 * Holds an image's place until it loads. Without a `src`, Chrome lays an image out as its alt text
 * and its height ignores the aspect ratio; a blank SVG of the same size lays out as the image will.
 */
function holdPlace(img: HTMLImageElement, width: number, height: number) {
  const blank = `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}"/>`;
  img.src = `data:image/svg+xml,${encodeURIComponent(blank)}`;
  img.dataset.ghLoading = "";
}

/** The image a click is about: the image itself, or a link that holds only an image, as GitHub wraps attachments. */
function pictureAt(target: Element, link: HTMLAnchorElement | null): HTMLImageElement | null {
  const img = target.closest<HTMLImageElement>("img[data-gh-src]");
  if (img !== null || link === null || link.textContent?.trim() !== "") return img;
  return link.querySelector<HTMLImageElement>("img[data-gh-src]");
}

/** A body or comment as GitHub rendered it, sanitised; images come through the core as data URLs. */
export function GithubHtml(props: { html: string; projectId: string }) {
  const conn = useConnection();
  let root!: HTMLDivElement;
  let live = true;
  let opening = false;
  onCleanup(() => {
    live = false;
  });

  createEffect(() => {
    root.innerHTML = sanitizeGithubHtml(props.html);
    for (const img of root.querySelectorAll<HTMLImageElement>("img[data-gh-src]")) {
      const url = img.dataset.ghSrc!;
      // GitHub sets these to the size it shows the image at.
      const width = Number(img.getAttribute("width"));
      const height = Number(img.getAttribute("height"));
      if (setRatio(img, width, height)) holdPlace(img, width, height);
      else img.addEventListener("load", () => setRatio(img, img.naturalWidth, img.naturalHeight), { once: true });
      imageData(conn, url).then(
        (src) => {
          if (!live) return;
          img.src = src;
          delete img.dataset.ghLoading;
        },
        () => {
          if (!live || !img.isConnected) return;
          const a = document.createElement("a");
          a.setAttribute("href", url);
          a.textContent = img.alt || "Image";
          if (img.closest("a") === null) img.replaceWith(a);
          else img.replaceWith(document.createTextNode(a.textContent));
        },
      );
    }
  });

  /** Opens the file as GitHub has it; the page's smaller copy stands in if that cannot be fetched. */
  function view(img: HTMLImageElement) {
    if (opening) return;
    opening = true;
    const shown = img.src;
    void conn
      .request("github.image", { url: img.dataset.ghSrc!, full: true })
      .then(dataUrl, () => shown)
      .then(async (src) => {
        if (live && img.isConnected) await openImageViewer({ sources: [src], index: 0, thumb: () => img });
      })
      .finally(() => {
        opening = false;
      });
  }

  const onClick = (event: MouseEvent) => {
    const target = event.target as Element;
    const link = target.closest("a");
    const picture = pictureAt(target, link);
    if (picture !== null) {
      event.preventDefault();
      if (event.type === "click" && picture.hasAttribute("src") && picture.dataset.ghLoading === undefined) view(picture);
      return;
    }
    if (link === null) return;
    event.preventDefault();
    if (event.type === "click") openLink(link.getAttribute("href"));
  };

  return <div ref={root} class="gh-md" onClick={onClick} onAuxClick={onClick} />;
}
