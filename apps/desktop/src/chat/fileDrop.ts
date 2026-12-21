import { createSignal } from "solid-js";
import { detectHost, type DroppedFile, type DroppedImage, type FileDrag } from "../shell/host";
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

const OUTSIDE = "Dropped files can be read only inside Feresa's window.";

export function readDroppedImage(path: string, maxBytes: number): Promise<DroppedImage> {
  const host = detectHost();
  if (host === undefined) return Promise.reject(new Error(OUTSIDE));
  return host.readDroppedImage(path, maxBytes);
}

export function describeDropped(path: string): Promise<DroppedFile> {
  const host = detectHost();
  if (host === undefined) return Promise.reject(new Error(OUTSIDE));
  return host.describeDropped(path);
}

const [picking, setPicking] = createSignal(0);

/** Windows' file picker is open, which the page cannot see for itself. */
export const pickingFiles = () => picking() > 0;

/** Windows' own file picker, inside Feresa's window; undefined elsewhere. */
export function pickFiles(): Promise<string[]> | undefined {
  const host = detectHost();
  if (host === undefined) return undefined;
  setPicking((n) => n + 1);
  return host.pickFiles().finally(() => setPicking((n) => n - 1));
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
