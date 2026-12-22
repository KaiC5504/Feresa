import { createResource, For, Show } from "solid-js";
import { useIsHere } from "../../devices/context";
import type { ImageInput } from "../../protocol/ImageInput";
import type { ImageRef } from "../../protocol/ImageRef";
import { messageOf } from "../../state/app";
import { fullPath, typedText } from "../attachments";
import { FileChip } from "../FileChip";
import { openImageViewer } from "../ImageViewer";
import type { ThreadStore } from "../threadStore";
import { bodyOf, type ItemProps } from "./shared";

const urlOf = (image: ImageInput) => `data:${image.media_type};base64,${image.data_base64}`;

function UserImage(props: { image: ImageRef; store: ThreadStore; onOpen(): void }) {
  const [data] = createResource(
    () => props.image.id,
    // A resource read in its error state throws, and nothing above would catch it.
    (id) => props.store.image(id).catch(() => undefined),
  );
  const ratio = () =>
    // Square until the image is known, so the row keeps its height while it loads.
    props.image.width && props.image.height ? `${props.image.width} / ${props.image.height}` : "1";
  return (
    <button
      type="button"
      class="user-image"
      style={{ "aspect-ratio": ratio() }}
      aria-label="View image"
      disabled={data() === undefined}
      onClick={() => props.onOpen()}
    >
      <Show when={data()}>{(image) => <img src={urlOf(image())} alt="Attached image" />}</Show>
    </button>
  );
}

export function UserMessage(props: ItemProps) {
  const body = bodyOf(props.item, "user_message");
  const here = useIsHere(props.store);
  const attachments = () => body().attachments ?? [];
  // Claude got the attachments as references after the text; here they show as chips instead.
  const text = () => typedText(body().text, attachments());
  const [sending, setSending] = props.store.local(props.item().id, "sendingNow", false);
  const [problem, setProblem] = props.store.local<string | undefined>(props.item().id, "sendNowProblem", undefined);
  let thumbs: HTMLDivElement | undefined;

  function view(index: number) {
    const images = body().images;
    void Promise.all(images.map((image) => props.store.image(image.id).then(urlOf, () => undefined))).then((urls) => {
      // A picture that did not load cannot be opened, and is left out of the viewer.
      const loaded = urls.flatMap((url, i) => (url === undefined ? [] : [{ url, i }]));
      void openImageViewer({
        sources: loaded.map((picture) => picture.url),
        index: loaded.findIndex((picture) => picture.i === index),
        thumb: (n) => thumbs?.querySelectorAll<HTMLElement>(".user-image")[loaded[n]!.i],
      });
    });
  }

  function sendNow() {
    setSending(true);
    setProblem(undefined);
    props.store
      .sendNow(props.item().id)
      .catch((error: unknown) => setProblem(messageOf(error)))
      .finally(() => setSending(false));
  }

  return (
    <div class="user">
      <div class="user-bubble">
        <Show when={body().images.length > 0}>
          <div class="user-images" ref={thumbs}>
            <For each={body().images}>
              {(image, i) => <UserImage image={image} store={props.store} onOpen={() => view(i())} />}
            </For>
          </div>
        </Show>
        <Show when={text() !== ""}>
          <p class="user-text">{text()}</p>
        </Show>
        <Show when={attachments().length > 0}>
          <div class="user-files">
            <For each={attachments()}>
              {(file) => (
                <FileChip path={file.path} folder={file.folder} title={fullPath(file.path, props.store.workdir())} />
              )}
            </For>
          </div>
        </Show>
      </div>
      {/* In a failed chat nothing runs that could take the message now; Retry sends it. */}
      <Show when={body().queued && props.store.status() !== "failed"}>
        <div class="user-queued">
          <span>Queued</span>
          <Show when={here()}>
            <button type="button" class="user-send-now" disabled={sending()} onClick={sendNow}>
              Send now
            </button>
          </Show>
        </div>
      </Show>
      <Show when={problem()}>
        {(text) => (
          <span class="notice-error" role="alert">
            {text()}
          </span>
        )}
      </Show>
    </div>
  );
}
