import { Show } from "solid-js";
import type { DraftImage } from "./draftImages";
import { ChatIcon } from "./icons";
import "./ImageCard.css";

/** A picture waiting to be sent: itself, its name and an ×. */
export function ImageCard(props: { image: DraftImage; onRemove?: () => void }) {
  return (
    <span class="composer-image in-stack">
      <img src={`data:${props.image.media_type};base64,${props.image.data_base64}`} alt="" />
      <span class="composer-image-name one-line" data-truncate>
        {props.image.name}
      </span>
      <Show when={props.onRemove}>
        {(remove) => (
          <button type="button" class="composer-image-remove round" aria-label={`Remove ${props.image.name}`} onClick={() => remove()()}>
            <ChatIcon name="close" />
          </button>
        )}
      </Show>
    </span>
  );
}
