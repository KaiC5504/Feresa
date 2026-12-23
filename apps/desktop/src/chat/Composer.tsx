import {
  createEffect,
  createResource,
  createSignal,
  For,
  type JSX,
  Match,
  on,
  onCleanup,
  onMount,
  Show,
  Switch,
  untrack,
} from "solid-js";
import { messageOf } from "../state/app";
import "./Composer.css";
import type { AgentKind } from "../protocol/AgentKind";
import type { FileAttachment } from "../protocol/FileAttachment";
import { thumbnail, withAttachments } from "./attachments";
import {
  type DraftFile,
  type DraftImage,
  heldFiles,
  heldImages,
  keepFiles,
  keepImages,
  loadFiles,
  loadImages,
} from "./draftImages";
import { joinDrafts, returnedTo, takeReturned } from "./drafts";
import { FileChip } from "./FileChip";
import {
  describeDropped,
  dropMention,
  fileName,
  isImagePath,
  onFileDrag,
  pickFiles,
  pointIsOn,
  readDroppedImage,
} from "./fileDrop";
import { ChatIcon } from "./icons";
import { openLink } from "./links";
import { chooseRemote, remoteChoice } from "./remoteChoice";
import { MentionPicker, mentionItems, mentionText } from "./pickers/MentionPicker";
import { type AgentPick, ModelPicker } from "./pickers/ModelPicker";
import { ModePicker } from "./pickers/ModePicker";
import { RemoteButton } from "./pickers/RemoteButton";
import { SlashPicker, slashItems } from "./pickers/SlashPicker";
import type { Suggestion } from "./pickers/Suggestions";
import type { Message, ThreadStore } from "./threadStore";

type Attached = DraftImage;
type Trigger = { kind: "mention" | "slash"; start: number; query: string };

export { chatDraftKey } from "./drafts";

/** A message as the box showed it: its images, and its files as chips. */
export type Shown = { images: DraftImage[]; files: DraftFile[] };

/** What the composer needs of a chat. */
export type ComposerStore = Pick<
  ThreadStore,
  | "phase"
  | "ids"
  | "thread"
  | "meta"
  | "running"
  | "searchFiles"
  | "workdir"
  | "prewarm"
  | "stop"
  | "setModel"
  | "setMode"
  | "setRemoteControl"
> & {
  /** As the chat's own send; `shown` is for a store that hands a failed message back elsewhere. */
  send(...args: [...Parameters<ThreadStore["send"]>, shown?: Shown]): Promise<void>;
};

const IMAGE_TYPES: Record<string, true> = { "image/png": true, "image/jpeg": true, "image/gif": true, "image/webp": true };
// The core takes requests of up to 32 MiB (its WebSocket frame limit) and closes the connection on a
// larger one. Images go as base64, a third larger than the file, and leave 1 MiB of that for the text.
const MAX_MESSAGE = 32 * 1024 * 1024 - 64 * 1024;
const MAX_IMAGES = MAX_MESSAGE - 1024 * 1024;
const IMAGES_MB = Math.floor((MAX_IMAGES * 3) / 4 / 1_000_000);
const TOO_LARGE = `That image is too large to send: the images in one message must stay under ${IMAGES_MB} MB in all.`;
const SEARCH_PAUSE_MS = 150;
/** How long a send waits for a draft's images and files to load before it goes without them. */
const IMAGES_WAIT_MS = 1500;

const base64Length = (bytes: number) => Math.ceil(bytes / 3) * 4;

/** The trigger the caret sits in: `@query` after a space or at the start, or `/query` as the whole draft. */
function triggerAt(text: string, caret: number): Trigger | undefined {
  const before = text.slice(0, caret);
  const slash = /^\/(\S*)$/.exec(before);
  if (slash) return { kind: "slash", start: 0, query: slash[1]! };
  const mention = /(^|\s)@([^\s@]*)$/.exec(before);
  if (mention) return { kind: "mention", start: before.length - mention[2]!.length - 1, query: mention[2]! };
  return undefined;
}

function readImage(file: File): Promise<Attached> {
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

export function Composer(props: {
  store: ComposerStore;
  /** Where the unsent text is kept between visits. */
  draftKey: string;
  placeholder?: string;
  /** The agent the chat runs, when there is no thread to tell it yet. */
  agent?: AgentKind;
  /** Offered in the model chip while the agent can still change. */
  agentPick?: AgentPick;
  /** Chips shown after the mode picker, on the line under the box. */
  chipsAfter?: JSX.Element;
  /** Where the chat works, at the start of the line under the box. */
  where?: JSX.Element;
  /** While true, nothing more can be sent. */
  busy?: boolean;
  /** Whether the chat offers Remote Control. */
  remote?: boolean;
  /** While set, the box takes nothing and says this instead; what is typed in it stays. */
  locked?: string;
  /** Once set, `to` takes the draft's place if that is still exactly `from`. */
  redraft?: { from: string; to: string };
  /** Set while the box holds a queued message open to change, which Send saves. */
  edit?: { mentions: string[]; onSave(message: Message, shown: Shown): Promise<void>; onCancel(): void };
  /** A message was sent from the box. */
  onSent?(): void;
}) {
  const store = props.store;
  let dock!: HTMLDivElement;
  let box!: HTMLTextAreaElement;
  let picker!: HTMLInputElement;
  const [draft, setDraft] = createSignal(localStorage.getItem(props.draftKey) ?? "");
  const [images, showImages] = createSignal<Attached[]>(heldImages(props.draftKey) ?? []);
  const [files, showFiles] = createSignal<DraftFile[]>(heldFiles(props.draftKey) ?? []);
  const [trigger, setTrigger] = createSignal<Trigger>();
  const [active, setActive] = createSignal(0);
  const [problem, setProblem] = createSignal<string>();
  const [search, setSearch] = createSignal<string>();
  const mentioned = new Set<string>(untrack(() => props.edit?.mentions));

  let saveTimer: ReturnType<typeof setTimeout> | undefined;
  function save() {
    clearTimeout(saveTimer);
    saveTimer = undefined;
    const text = draft();
    try {
      if (text === "") localStorage.removeItem(props.draftKey);
      else localStorage.setItem(props.draftKey, text);
    } catch {
      // A full or blocked storage loses the saved draft, never the text in the box.
    }
  }
  onCleanup(save);
  onMount(() => {
    box.value = draft();
    if (props.edit === undefined) return;
    box.focus();
    box.setSelectionRange(box.value.length, box.value.length);
  });

  function setImages(next: Attached[]) {
    showImages(next);
    keepImages(props.draftKey, next);
  }
  function setFiles(next: DraftFile[]) {
    showFiles(next);
    keepFiles(props.draftKey, next);
  }
  // After a restart the draft's images and files come from the database a moment after its text; a
  // send waits for them.
  let attachedLoading = heldImages(props.draftKey) === undefined || heldFiles(props.draftKey) === undefined;
  let sendWhenLoaded = false;
  function attachedLoaded() {
    attachedLoading = false;
    if (sendWhenLoaded) {
      sendWhenLoaded = false;
      send();
    }
  }
  if (attachedLoading) {
    let gone = false;
    const giveUp = setTimeout(attachedLoaded, IMAGES_WAIT_MS);
    onCleanup(() => {
      gone = true;
      clearTimeout(giveUp);
    });
    void Promise.all([loadImages(props.draftKey), loadFiles(props.draftKey)]).then(([found, foundFiles]) => {
      if (gone) return;
      clearTimeout(giveUp);
      // What was added while it loaded goes after the kept ones.
      const added = images().filter((image) => !found.some((kept) => kept.data_base64 === image.data_base64));
      if (found.length > 0) setImages([...found, ...added]);
      const addedFiles = files().filter((file) => !foundFiles.some((kept) => kept.path === file.path));
      if (foundFiles.length > 0) setFiles([...foundFiles, ...addedFiles]);
      attachedLoaded();
    });
  }
  createEffect(() => {
    const back = returnedTo(props.draftKey);
    if (back === undefined) return;
    untrack(() => {
      takeReturned(props.draftKey);
      if (draft() === "" || draft() === back.text) {
        box.value = back.text;
        setDraft(back.text);
        setImages(back.images);
        setFiles(back.files);
      } else {
        // Something new is being typed: what came back goes before it, so neither is lost.
        const joined = joinDrafts(back, { text: draft(), images: images(), files: files() });
        box.value = joined.text;
        setDraft(joined.text);
        setImages(joined.images);
        setFiles(joined.files);
        save();
      }
      setProblem(back.problem);
    });
  });
  createEffect(
    on(
      () => props.redraft,
      (change) => {
        if (change === undefined || draft() !== change.from) return;
        box.value = change.to;
        setDraft(change.to);
        save();
      },
    ),
  );
  // A new chat has nothing to read yet, so it opens ready for typing.
  createEffect(
    on(
      () => store.phase() === "ready" && store.ids().length === 0,
      (empty) => {
        if (empty) box.focus();
      },
    ),
  );

  // The file search waits for a pause in typing, so a fast typist sends one search, not one per key.
  let searchTimer: ReturnType<typeof setTimeout> | undefined;
  createEffect(
    on(trigger, (t) => {
      clearTimeout(searchTimer);
      if (t?.kind !== "mention") return setSearch(undefined);
      searchTimer = setTimeout(() => setSearch(t.query), SEARCH_PAUSE_MS);
    }),
  );
  onCleanup(() => clearTimeout(searchTimer));

  const [matches] = createResource(search, (query) => store.searchFiles(query).catch((): string[] => []));

  const suggestions = (): Suggestion[] => {
    const t = trigger();
    if (t?.kind === "slash") return slashItems(store.meta().slash_commands, t.query);
    if (t?.kind === "mention") return mentionItems(matches.latest ?? []);
    return [];
  };

  createEffect(on(suggestions, () => setActive(0)));

  function onInput() {
    store.prewarm();
    setDraft(box.value);
    setProblem(undefined);
    setTrigger(triggerAt(box.value, box.selectionStart));
    // Written a moment after typing stops, so each keystroke costs no storage write.
    clearTimeout(saveTimer);
    saveTimer = setTimeout(save, 400);
  }

  // The button shows the chat's choice, off until one is made; whether the link is live is a cue of its own.
  const [remoteVersion, setRemoteVersion] = createSignal(0);
  const remoteOn = () => {
    remoteVersion();
    const id = store.thread()?.id;
    return (id === undefined ? undefined : remoteChoice(id)) ?? meta().remote_control !== undefined;
  };
  function toggleRemoteControl() {
    const next = !remoteOn();
    const id = store.thread()?.id;
    if (id !== undefined) chooseRemote(id, next);
    setRemoteVersion((n) => n + 1);
    store.setRemoteControl(next).catch((error: unknown) => {
      setProblem(messageOf(error));
    });
  }

  function pick(item: Suggestion) {
    const t = trigger();
    if (t === undefined) return;
    const caret = box.selectionStart;
    const insert = t.kind === "slash" ? `/${item.value} ` : `@${mentionText(item.value)} `;
    if (t.kind === "mention") mentioned.add(item.value);
    const next = box.value.slice(0, t.start) + insert + box.value.slice(caret);
    box.value = next;
    const at = t.start + insert.length;
    box.setSelectionRange(at, at);
    setDraft(next);
    setTrigger(undefined);
    box.focus();
    save();
  }

  function send() {
    if (props.busy || props.locked !== undefined) return;
    if (attachedLoading) {
      sendWhenLoaded = true;
      return;
    }
    const text = draft().trim();
    const attached = images();
    const attachedFiles = files();
    if (text === "" && attached.length === 0 && attachedFiles.length === 0) return;
    const attachments = attachedFiles.map(({ path, folder }): FileAttachment => {
      const sent = dropMention(path, store.workdir());
      return folder ? { path: sent, folder } : { path: sent };
    });
    const message = withAttachments(text, attachments);
    const mentions = [
      ...new Set([
        ...[...mentioned].filter((path) => text.includes(`@${mentionText(path)}`)),
        ...attachments.map((file) => file.path),
      ]),
    ];
    const payload = attached.map(({ media_type, data_base64 }) => ({ media_type, data_base64 }));
    const size = new TextEncoder().encode(JSON.stringify({ text: message, mentions, attachments })).length;
    if (size + payload.reduce((sum, image) => sum + image.data_base64.length, 0) > MAX_MESSAGE) {
      setProblem("That message is too large to send: keep it under 32 MB, images included.");
      return;
    }
    box.value = "";
    setDraft("");
    setImages([]);
    setFiles([]);
    setTrigger(undefined);
    save();
    const shown = { images: attached, files: attachedFiles };
    props.onSent?.();
    const sent =
      props.edit === undefined
        ? store.send(message, payload, mentions, attachments, shown)
        : props.edit.onSave({ text: message, images: payload, mentions, attachments }, shown);
    if (props.edit === undefined) mentioned.clear();
    sent.catch((error: unknown) => {
      // Chips and images added since Send stay, after the ones that come back; the text comes back
      // only into an empty box, so nothing typed since is overwritten.
      if (draft() === "") {
        box.value = text;
        setDraft(text);
      }
      setImages([...attached, ...images()]);
      setFiles([...attachedFiles, ...files().filter((file) => !attachedFiles.some((f) => f.path === file.path))]);
      save();
      setProblem(messageOf(error));
    });
  }

  function onKeyDown(event: KeyboardEvent) {
    const list = suggestions();
    if (trigger() !== undefined && list.length > 0) {
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        event.preventDefault();
        const step = event.key === "ArrowDown" ? 1 : -1;
        setActive((i) => (i + step + list.length) % list.length);
        return;
      }
      if ((event.key === "Enter" && !event.shiftKey) || event.key === "Tab") {
        event.preventDefault();
        const item = list[active()];
        if (item) pick(item);
        return;
      }
    }
    if (event.key === "Escape" && trigger() !== undefined) {
      event.preventDefault();
      setTrigger(undefined);
      return;
    }
    if (event.key === "Escape" && props.edit !== undefined) {
      event.preventDefault();
      props.edit.onCancel();
      return;
    }
    if (event.key === "Escape" && store.running()) {
      event.preventDefault();
      void store.stop().catch(() => {});
      return;
    }
    if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
      event.preventDefault();
      send();
    }
  }

  async function attach(list: FileList | File[] | null | undefined) {
    const found = [...(list ?? [])].filter((file) => file.type.startsWith("image/"));
    if (found.length === 0) return false;
    const refused = found.find((file) => !IMAGE_TYPES[file.type]);
    if (refused !== undefined) {
      setProblem(`Feresa can send PNG, JPEG, GIF and WebP images, not ${refused.type}.`);
      return true;
    }
    const held = images().reduce((sum, image) => sum + image.data_base64.length, 0);
    if (found.reduce((sum, file) => sum + base64Length(file.size), held) > MAX_IMAGES) {
      setProblem(TOO_LARGE);
      return true;
    }
    setProblem(undefined);
    const read = await Promise.all(found.map(readImage));
    setImages([...images(), ...read]);
    return true;
  }

  const onPaste = (event: ClipboardEvent) => {
    const list = [...(event.clipboardData?.files ?? [])];
    if (list.some((file) => file.type.startsWith("image/"))) {
      event.preventDefault();
      void attach(list);
    }
  };

  const hasFiles = (event: DragEvent) => event.dataTransfer?.types.includes("Files") ?? false;

  // The whole view the composer sits in takes drops from Explorer, not only the box.
  const [dropping, setDropping] = createSignal(false);
  onCleanup(
    onFileDrag((drag) => {
      if (drag.type === "leave" || props.locked !== undefined) return setDropping(false);
      const inside = pointIsOn(dock.closest("[data-drop-zone]") ?? dock, drag.x, drag.y);
      if (drag.type === "over") return setDropping(inside);
      setDropping(false);
      if (inside) addPaths(drag.paths);
    }),
  );

  /** Images Claude takes are attached as a paste is; any other file, and a folder, becomes a chip. */
  function addPaths(paths: string[]) {
    const others = paths.filter((path) => !isImagePath(path));
    if (others.length > 0) void attachFiles(others);
    const pictures = paths.filter(isImagePath);
    if (pictures.length > 0) void attachDropped(pictures);
  }

  /** A file that cannot be read is left out with why; the others still go in. */
  async function attachFiles(paths: string[]) {
    const read: DraftFile[] = [];
    let failed: string | undefined;
    for (const path of paths) {
      if (files().some((file) => file.path === path) || read.some((file) => file.path === path)) continue;
      try {
        const found = await describeDropped(path);
        if (found.kind === "folder") {
          read.push({ path, folder: true });
        } else {
          const thumb = found.preview && (await thumbnail(found.preview));
          read.push(thumb === undefined ? { path } : { path, thumb });
        }
      } catch (error) {
        failed = messageOf(error);
      }
    }
    setProblem(failed);
    if (read.length > 0) setFiles([...files(), ...read]);
  }

  function pickAttachments() {
    const picking = pickFiles();
    if (picking === undefined) return picker.click();
    picking.then(addPaths, (error: unknown) => setProblem(messageOf(error)));
  }

  /** All or none, as a paste: each read is held to the room the message has left. */
  async function attachDropped(paths: string[]) {
    let held = images().reduce((sum, image) => sum + image.data_base64.length, 0);
    const read: Attached[] = [];
    try {
      for (const path of paths) {
        const image = await readDroppedImage(path, Math.floor(((MAX_IMAGES - held) * 3) / 4));
        if (image.kind === "too_large") return setProblem(TOO_LARGE);
        if (image.kind === "unsupported") {
          return setProblem(`Feresa can send PNG, JPEG, GIF and WebP images, and ${fileName(path)} is none of them.`);
        }
        read.push({ name: fileName(path), media_type: image.media_type, data_base64: image.data_base64 });
        held += image.data_base64.length;
      }
    } catch (error) {
      return setProblem(messageOf(error));
    }
    setProblem(undefined);
    setImages([...images(), ...read]);
  }

  const meta = store.meta;
  const accountWarning = () => {
    const account = meta().account;
    if (account === "api_key") return "Not on your subscription: runs on an API key";
    if (account === "other") return "Not on your subscription: runs on another kind of account";
    return undefined;
  };
  const canSend = () => draft().trim() !== "" || images().length > 0 || files().length > 0;

  return (
    <div class="composer-dock" ref={dock}>
      <div
        class="composer"
        classList={{ "composer-off": props.locked !== undefined }}
        inert={props.locked !== undefined}
        data-dropping={dropping() ? "" : undefined}
        data-editing={props.edit === undefined ? undefined : ""}
        onDragOver={(event) => {
          if (hasFiles(event)) event.preventDefault();
        }}
        onDrop={(event) => {
          if (!hasFiles(event)) return;
          event.preventDefault();
          void attach(event.dataTransfer?.files);
        }}
      >
        <Show when={dropping()}>
          <div class="composer-drop" aria-hidden="true">
            <ChatIcon name="clip" />
            Drop to add to your message
          </div>
        </Show>
        <Show when={trigger()}>
          {(t) => (
            <Switch>
              <Match when={t().kind === "slash"}>
                <SlashPicker
                  items={suggestions()}
                  active={active()}
                  known={store.meta().slash_commands.length > 0}
                  onPick={pick}
                  onHover={setActive}
                />
              </Match>
              <Match when={t().kind === "mention"}>
                <MentionPicker items={suggestions()} active={active()} onPick={pick} onHover={setActive} />
              </Match>
            </Switch>
          )}
        </Show>
        <Show when={images().length > 0}>
          <div class="composer-images">
            <For each={images()}>
              {(image) => (
                <span class="composer-image">
                  <img src={`data:${image.media_type};base64,${image.data_base64}`} alt="" />
                  <span class="composer-image-name" data-truncate>
                    {image.name}
                  </span>
                  <button
                    type="button"
                    class="composer-image-remove"
                    aria-label={`Remove ${image.name}`}
                    onClick={() => setImages(images().filter((i) => i !== image))}
                  >
                    <ChatIcon name="close" />
                  </button>
                </span>
              )}
            </For>
          </div>
        </Show>
        <Show when={files().length > 0}>
          <div class="composer-files">
            <For each={files()}>
              {(file) => (
                <FileChip
                  path={file.path}
                  folder={file.folder}
                  thumb={file.thumb}
                  title={file.path}
                  onRemove={() => setFiles(files().filter((f) => f !== file))}
                />
              )}
            </For>
          </div>
        </Show>
        <Show when={problem()}>
          {(text) => (
            <p class="composer-problem" role="alert">
              {text()}
            </p>
          )}
        </Show>
        {/* Typed text hides the placeholder that would say it. */}
        <Show when={draft() !== "" && props.locked}>{(why) => <p class="composer-locked">{why()}</p>}</Show>
        <textarea
          ref={box}
          class="composer-input"
          aria-label="Message"
          disabled={props.locked !== undefined}
          placeholder={props.locked ?? props.placeholder ?? "Ask Claude anything. @ for files, / for commands"}
          rows={1}
          onInput={onInput}
          onKeyDown={onKeyDown}
          onPaste={onPaste}
          onClick={() => setTrigger(triggerAt(box.value, box.selectionStart))}
          onFocus={() => store.prewarm()}
          onBlur={save}
        />
        <div class="composer-bar">
          <button type="button" class="composer-attach" aria-label="Attach" onClick={pickAttachments}>
            <ChatIcon name="clip" />
          </button>
          <input
            ref={picker}
            type="file"
            accept={Object.keys(IMAGE_TYPES).join(",")}
            multiple
            hidden
            onChange={() => {
              void attach([...(picker.files ?? [])]);
              picker.value = "";
            }}
          />
          <div class="composer-actions">
            <ModelPicker
              meta={meta()}
              agent={props.agent ?? store.thread()?.agent ?? "claude"}
              agentPick={props.agentPick}
              onModel={(model, effort) => void store.setModel(model, effort)}
            />
            <Show when={store.running() && canSend() && props.edit === undefined}>
              <button type="button" class="composer-round composer-queue" aria-label="Queue message" onClick={send}>
                <ChatIcon name="up" />
              </button>
            </Show>
            <Show
              when={store.running() && props.edit === undefined}
              fallback={
                <button
                  type="button"
                  class="composer-round composer-send"
                  aria-label={props.edit === undefined ? "Send" : "Save"}
                  disabled={!canSend() || props.busy}
                  onClick={send}
                >
                  <ChatIcon name={props.edit === undefined ? "up" : "check"} />
                </button>
              }
            >
              <button type="button" class="composer-round" aria-label="Stop" onClick={() => void store.stop()}>
                <ChatIcon name="stop" class="composer-stop" />
              </button>
            </Show>
          </div>
        </div>
      </div>
      <div class="composer-under">
        <div class="composer-where">{props.where}</div>
        <div class="composer-how" classList={{ "composer-off": props.locked !== undefined }} inert={props.locked !== undefined}>
          <ModePicker meta={meta()} onMode={(mode) => void store.setMode(mode)} />
          {props.chipsAfter}
          <Show when={props.remote !== false}>
            <RemoteButton
              on={remoteOn()}
              remote={meta().remote_control}
              onToggle={toggleRemoteControl}
              onOpenLink={(url) => openLink(url)}
            />
          </Show>
        </div>
      </div>
      <Show when={accountWarning()}>
        {(warning) => (
          <p class="composer-meta">
            <span class="composer-warn">{warning()}</span>
          </p>
        )}
      </Show>
    </div>
  );
}
