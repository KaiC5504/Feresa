import { createMemo, For, Match, Show, Switch } from "solid-js";
import { useDraftsEnv } from "../../drafts/context";
import "../../drafts/drafts.css";
import { FolderRows } from "../../drafts/FolderRows";
import { Button } from "../../ui/Button";
import { GhIcon } from "../../github/icons";
import { issuesOf } from "../../github/links";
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
  const completed = () => body().completed ?? [];
  const howToTest = () => body().how_to_test ?? [];
  const titleOf = (number: number) => {
    const on = session();
    return on === undefined ? undefined : issuesOf(on).find((issue) => issue.number === number)?.title;
  };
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
              <Show when={!completed().some((one) => one.issue !== undefined)}>
                <span class="draft-meta">{body().summary}</span>
              </Show>
            </Match>
            <Match when={true}>
              <span class="draft-title">Changed since this check</span>
              <span class="draft-meta">Claude checks again when the new work is done.</span>
            </Match>
          </Switch>
        </div>
        <Show when={completed().length > 0}>
          <section class="safe-part">
            <h3>Completed</h3>
            <For each={completed()}>
              {(one) => (
                <>
                  <Show when={one.issue}>
                    {(number) => (
                      <p class="safe-issue">
                        <GhIcon name="issueDone" class="gh-tone-done" />
                        <span class="draft-number">#{number()}</span>
                        <span>{titleOf(number())}</span>
                      </p>
                    )}
                  </Show>
                  <ul>
                    <For each={one.done}>{(line) => <li>{line}</li>}</For>
                  </ul>
                </>
              )}
            </For>
          </section>
        </Show>
        <Show when={howToTest().length > 0}>
          <section class="safe-part">
            <h3>How to test it</h3>
            <ol>
              <For each={howToTest()}>{(step) => <li>{step}</li>}</For>
            </ol>
          </section>
        </Show>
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
