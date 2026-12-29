import { pick } from "../picker/request";
import { detectHost, type FileDrag, type FileDrops } from "../shell/host";
import { shownPath } from "./paths";

const handlers = new Set<(drag: FileDrag) => void>();
let listening = false;

/** Follows files dragged in from outside the window; one listener in the shell serves every view. */
export function onFileDrag(handler: (drag: FileDrag) => void): () => void {
  handlers.add(handler);
  const host = detectHost();
  if (!listening && host !== undefined) {
    listening = true;
    host.onFileDrag((drag) => {
      for (const each of handlers) each(drag);
    });
  }
  return () => void handlers.delete(handler);
}

function askHost<T>(ask: (host: FileDrops) => Promise<T>): Promise<T> {
  const host = detectHost();
  return host === undefined ? Promise.reject(new Error("Dropped files can be read only inside Feresa's window.")) : ask(host);
}

export const readDroppedImage = (path: string, maxBytes: number) => askHost((host) => host.readDroppedImage(path, maxBytes));
export const describeDropped = (path: string) => askHost((host) => host.describeDropped(path));

/** Feresa's own file picker; undefined outside its window, where picked files could not be read. */
export function pickFiles(): Promise<string[]> | undefined {
  return detectHost() === undefined ? undefined : pick("files");
}

/** Whether the point is on `zone` itself, not on something laid over it such as a dialog. */
export function pointIsOn(zone: Element, x: number, y: number): boolean {
  const hit = document.elementFromPoint(x, y);
  return hit !== null && zone.contains(hit);
}

/** The kinds the composer attaches as images; any other file or folder becomes a chip. */
export const isImagePath = (path: string) => /\.(png|jpe?g|gif|webp)$/i.test(path);

/** A dropped file or folder from the session's folder when it is inside it, otherwise in full. */
export function dropMention(path: string, workdir: string | undefined): string {
  const shown = shownPath(path, workdir);
  return shown === "." ? path : shown;
}

export const fileName = (path: string) => path.slice(Math.max(path.lastIndexOf("\\"), path.lastIndexOf("/")) + 1) || path;
