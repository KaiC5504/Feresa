import { createMemo, For, Match, Show, Switch } from "solid-js";
import { useDraftsEnv } from "../../drafts/context";
import "../../drafts/drafts.css";
import { FolderRows } from "../../drafts/FolderRows";
import { Button } from "../../ui/Button";
import { ChatIcon } from "../icons";
import { bodyOf, type ItemProps } from "./shared";

/** Claude finished the session and Feresa found nothing it would lose. */
export function SafeToRemove(props: ItemProps) {
  const body = bodyOf(props.item, "safe_to_remove");
  const env = useDraftsEnv();
  const session = createMemo(() => {
    const id = props.store.thread()?.session_id;
    return env.sessions().find((s) => s.id === id);
  });
  const isLatest = createMemo(() => {
    const done = props.store.ids().findLast((id) => {
      const other = props.store.item(id)().body;
      return other.type === "safe_to_remove" && other.status === "done";
    });
    return done === props.item().id;
  });
  const holds = () => session()?.safe_to_remove === true && isLatest();
  const working = () => body().status === "pending" || body().status === "running";

  return (
    <Show
      when={body().status === "done"}
      fallback={
        <p class="safe-line">{working() ? "Checking whether this session can go…" : "Not safe to remove yet"}</p>
      }
    >
      <div class="draft-card" classList={{ "safe-old": !holds() }}>
        <div class="draft-head">
          <ChatIcon name="check" />
          <Switch>
            <Match when={holds()}>
              <span class="draft-title">Safe to remove this session</span>
              <span class="draft-acts">
                <Button size="sm" onClick={() => env.askDelete?.(session()!.id)}>
                  Delete session
                </Button>
              </span>
              <span class="draft-meta">{body().summary}</span>
            </Match>
            <Match when={true}>
              <span class="draft-title">Changed since this check</span>
              <span class="draft-meta">Claude checks again when the new work is done.</span>
            </Match>
          </Switch>
        </div>
        <Show when={holds() && body().facts.length > 0}>
          <ul class="safe-facts">
            <For each={body().facts}>
              {(fact) => (
                <li>
                  <ChatIcon name="check" />
                  <span>{fact}</span>
                </li>
              )}
            </For>
          </ul>
        </Show>
        <Show when={holds() && (body().still_here?.length ?? 0) > 0}>
          <p class="folder-lead">Still here, not known to be this session's:</p>
          <FolderRows folders={body().still_here!} threadId={props.store.thread()!.id} />
        </Show>
      </div>
    </Show>
  );
}
