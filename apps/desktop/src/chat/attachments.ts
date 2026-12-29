import type { FileAttachment } from "../protocol/FileAttachment";
import type { DraftImage } from "./draftImages";
import { fileName } from "./fileDrop";
import { shownPath } from "./paths";
import { mentionText } from "./pickers/MentionPicker";

export type FileKind = "pdf" | "video" | "audio" | "archive" | "code" | "text" | "sheet" | "image" | "file" | "folder";

const EXTENSIONS: Record<Exclude<FileKind, "file" | "folder">, string> = {
  pdf: "pdf",
  video: "mp4 m4v mov mkv webm avi wmv flv mpg mpeg 3gp mts m2ts",
  audio: "mp3 wav flac aac ogg oga opus m4a wma aif aiff mid midi",
  archive: "zip rar 7z tar gz tgz bz2 xz zst iso cab",
  code: "rs ts tsx js jsx mjs cjs py go java kt kts swift c h cpp hpp cc cs rb php lua dart sh bash ps1 psm1 bat cmd sql html htm css scss sass less json jsonc toml yaml yml xml vue svelte zig ex exs scala gd glsl hlsl wgsl ini cfg",
  text: "txt md markdown log rtf doc docx odt tex rst",
  sheet: "xls xlsx xlsm ods csv tsv numbers",
  image: "png jpg jpeg gif webp bmp svg heic heif tif tiff ico avif psd jxl raw",
};

const KINDS = new Map<string, FileKind>(
  Object.entries(EXTENSIONS).flatMap(([kind, list]) => list.split(" ").map((ext) => [ext, kind as FileKind] as const)),
);

function extension(path: string): string {
  const name = fileName(path);
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(dot + 1).toLowerCase() : "";
}

export function fileKind(path: string, folder?: boolean): FileKind {
  if (folder) return "folder";
  return KINDS.get(extension(path)) ?? "file";
}

/** The chip's second line: the extension as people say it, or what it is when it has none. */
export function kindLabel(path: string, folder?: boolean): string {
  if (folder) return "Folder";
  return extension(path).toUpperCase() || "File";
}

/** A long name cut in its middle, so its start and its extension both show. */
export function middleTruncate(name: string, max = 26): string {
  if (name.length <= max) return name;
  const tail = Math.min(Math.max(extension(name).length + 5, Math.floor((max - 1) / 3)), max - 6);
  return `${name.slice(0, max - 1 - tail)}…${name.slice(-tail)}`;
}

/** The pictures Claude takes as they are. */
export const IMAGE_TYPES: Record<string, true> = { "image/png": true, "image/jpeg": true, "image/gif": true, "image/webp": true };
// The core takes requests of up to 32 MiB (its WebSocket frame limit) and closes the connection on a
// larger one. Files go as base64, a third larger than they are, and leave 1 MiB of that for the text.
export const MAX_MESSAGE = 32 * 1024 * 1024 - 64 * 1024;
export const MAX_FILES = MAX_MESSAGE - 1024 * 1024;
export const FILES_MB = Math.floor((MAX_FILES * 3) / 4 / 1_000_000);

export const base64Length = (bytes: number) => Math.ceil(bytes / 3) * 4;

export const dataUrl = (image: { media_type: string; data_base64: string }) => `data:${image.media_type};base64,${image.data_base64}`;

/** A pasted or picked file as it is sent. */
export function readFile(file: File): Promise<DraftImage> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const url = String(reader.result);
      resolve({ name: file.name || "Pasted image", media_type: file.type, data_base64: url.slice(url.indexOf(",") + 1) });
    };
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(file);
  });
}

const isAbsolute = (path: string) => /^(?:[a-z]:[\\/]|[\\/]{2})/i.test(path);

/** A path as sent, made whole again against the chat's folder for the chip's tooltip. */
export function fullPath(path: string, workdir: string | undefined): string {
  if (isAbsolute(path) || workdir === undefined || workdir === "") return path;
  return `${workdir.replace(/[\\/]+$/, "")}\\${path.replace(/\//g, "\\")}`;
}

/** A full path inside `from` moved to the same place inside `to`; a path outside `from` stays as it is. */
export function movedPath(path: string, from: string, to: string): string {
  const inside = shownPath(path, from);
  if (inside === ".") return to;
  return inside === path ? path : fullPath(inside, to);
}

const references = (attachments: FileAttachment[]) => attachments.map((file) => `@${mentionText(file.path)}`).join(" ");

/** The message Claude gets: the text, then each attachment as the `@` reference the picker writes. */
export function withAttachments(text: string, attachments: FileAttachment[]): string {
  if (attachments.length === 0) return text;
  const refs = references(attachments);
  return text === "" ? refs : `${text}\n\n${refs}`;
}

/** The text as typed, without the references `withAttachments` put after it. */
export function typedText(text: string, attachments: FileAttachment[]): string {
  if (attachments.length === 0) return text;
  const refs = references(attachments);
  if (text === refs) return "";
  return text.endsWith(`\n\n${refs}`) ? text.slice(0, -(refs.length + 2)) : text;
}

/** Thumbnails are drawn this many pixels square: enough for the 32 px tile at 300 %. */
const THUMB_PX = 96;

/** A small PNG of an image the webview draws, or undefined when it cannot draw it. */
export async function thumbnail(image: { media_type: string; data_base64: string }): Promise<string | undefined> {
  try {
    const picture = new Image();
    picture.src = dataUrl(image);
    await picture.decode();
    const canvas = document.createElement("canvas");
    canvas.width = THUMB_PX;
    canvas.height = THUMB_PX;
    const context = canvas.getContext("2d");
    if (context === null) return undefined;
    const { naturalWidth: width, naturalHeight: height } = picture;
    const side = Math.min(width, height);
    // Cropped to a centred square, as the tile shows it; an SVG with no size of its own is fitted whole.
    if (side > 0) {
      context.drawImage(picture, (width - side) / 2, (height - side) / 2, side, side, 0, 0, THUMB_PX, THUMB_PX);
    } else {
      context.drawImage(picture, 0, 0, THUMB_PX, THUMB_PX);
    }
    return canvas.toDataURL("image/png");
  } catch {
    return undefined;
  }
}
