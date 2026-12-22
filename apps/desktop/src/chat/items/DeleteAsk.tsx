import { Show } from "solid-js";
import { FolderRows } from "../../drafts/FolderRows";
import { ChatIcon } from "../icons";
import { bodyOf, type ItemProps } from "./shared";

/** Claude asks the owner to delete folders it may not delete itself. */
export function DeleteAsk(props: ItemProps) {
  const body = bodyOf(props.item, "delete_ask");
  const working = () => body().status === "pending" || body().status === "running";
  const one = () => body().folders.length === 1;
  return (
    <Show
      when={body().status === "done"}
      fallback={<p class="safe-line">{working() ? "Looking at the folders to delete…" : "No folder to delete was shown"}</p>}
    >
      <div class="draft-card" aria-label="Folders to delete">
        <div class="draft-head">
          <ChatIcon name="folder" />
          <span class="draft-title">{`Claude asks to delete ${one() ? "a folder" : `${body().folders.length} folders`}`}</span>
          <span class="draft-meta">{`Feresa does not know that this session made ${one() ? "it" : "them"}.`}</span>
        </div>
        <FolderRows folders={body().folders} threadId={props.store.thread()!.id} />
      </div>
    </Show>
  );
}
