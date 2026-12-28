import { Show } from "solid-js";
import { ConfirmDialog } from "../flows/Dialog";
import type { ItemTools } from "./itemTools";

/** Asks before a comment is deleted. It is the page's, as the comment goes from the timeline while it is being deleted. */
export function DeleteComment(props: { tools: ItemTools; /** The comment is only in Feresa. */ kept: boolean }) {
  return (
    <Show when={props.tools.deleting()} keyed>
      {(id) => (
        <ConfirmDialog
          title="Delete this comment?"
          body={props.kept ? "It cannot be brought back." : "GitHub cannot bring it back."}
          action="Delete"
          onConfirm={async () => {
            await props.tools.change({ type: "delete_comment", id });
            props.tools.endEdit(id);
          }}
          onClose={() => props.tools.askDelete()}
        />
      )}
    </Show>
  );
}
