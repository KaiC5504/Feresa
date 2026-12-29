import { Show } from "solid-js";
import { type FileKind, fileKind, kindLabel, middleTruncate } from "./attachments";
import "./FileChip.css";
import { fileName } from "./fileDrop";
import { ChatIcon, type ChatIconName } from "./icons";

/** PDF has its own mark. */
const ICONS: Record<FileKind, ChatIconName | undefined> = {
  pdf: undefined,
  video: "video",
  audio: "audio",
  archive: "archive",
  code: "code",
  text: "doc",
  sheet: "sheet",
  image: "image",
  file: "file",
  folder: "folder",
};

/** A document with a "PDF" band across it, the letters cut out of the band on whole units. */
function PdfIcon() {
  return (
    <svg class="icon" viewBox="0 0 24 24" aria-hidden="true">
      <path d="M6 9V3h8l4 4v2M14 3v4h4M6 20v1h12v-1" />
      <path
        class="file-chip-pdf"
        fill-rule="evenodd"
        d="M5 11h13a1 1 0 0 1 1 1v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1v-5a1 1 0 0 1 1-1zM6 12h3v3H7v2H6zM7 13h1v1H7zM10 12h2v1h1v3h-1v1h-2zM11 13h1v3h-1zM14 12h3v1h-2v1h2v1h-2v2h-1z"
      />
    </svg>
  );
}

/** The mark of a file's kind, by its name, or of a folder. */
export function KindIcon(props: { path: string; folder?: boolean }) {
  return (
    <Show when={ICONS[fileKind(props.path, props.folder)]} fallback={<PdfIcon />}>
      {(icon) => <ChatIcon name={icon()} />}
    </Show>
  );
}

/** A file or folder sent with a message: its kind, its name, and in the message box an ×. */
export function FileChip(props: { path: string; folder?: boolean; thumb?: string; title: string; onRemove?: () => void }) {
  const name = () => fileName(props.path);
  const kind = () => fileKind(props.path, props.folder);
  return (
    <span class="file-chip" title={props.title} data-kind={kind()}>
      <span class="file-chip-icon">
        <Show
          when={props.thumb}
          fallback={<KindIcon path={props.path} folder={props.folder} />}
        >
          {(thumb) => <img src={thumb()} alt="" />}
        </Show>
      </span>
      <span class="file-chip-text in-stack">
        <span class="file-chip-name one-line">{middleTruncate(name())}</span>
        <span class="file-chip-kind">{kindLabel(props.path, props.folder)}</span>
      </span>
      <Show when={props.onRemove}>
        {(remove) => (
          <button
            type="button"
            class="file-chip-remove round"
            aria-label={`Remove ${name()}`}
            onClick={() => remove()()}
          >
            <ChatIcon name="close" />
          </button>
        )}
      </Show>
    </span>
  );
}
