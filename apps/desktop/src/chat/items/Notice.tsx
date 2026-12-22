import { createMemo, For, Show } from "solid-js";
import { useMoves } from "../../devices/context";
import { messageOf } from "../../state/app";
import { Button } from "../../ui/Button";
import { CompactLine, landedState } from "../CompactCard";
import { ChatIcon } from "../icons";
import { useOpenUrl } from "../linksContext";
import type { ThreadStore } from "../threadStore";
import { bodyOf, type ItemProps } from "./shared";

/** Splitting a notice on it puts each link at an odd index. */
const LINK = /(https:\/\/\S+)/;

function lastNotice(store: ThreadStore) {
  const ids = store.ids();
  for (let i = ids.length - 1; i >= 0; i--) if (store.kindOf(ids[i]!) === "notice") return ids[i];
  return undefined;
}

export function Notice(props: ItemProps) {
  const body = bodyOf(props.item, "notice");
  const [landed, setLanded] = landedState(props.store, props.item().id);
  return (
    <Show when={body().compacted} fallback={<TextNotice {...props} />}>
      {(compacted) => <CompactLine compacted={compacted()} landed={landed()} onSettled={() => setLanded({})} />}
    </Show>
  );
}

/** Every other notice, and a compaction stored before its figures were kept. */
function TextNotice(props: ItemProps) {
  const body = bodyOf(props.item, "notice");
  const openUrl = useOpenUrl();
  const moves = useMoves();
  const here = () => moves.placeOf(props.store.thread()?.id ?? "") === undefined;
  const offersRetry = createMemo(
    () => here() && props.store.status() === "failed" && lastNotice(props.store) === props.item().id,
  );
  const [busy, setBusy] = props.store.local(props.item().id, "retrying", false);
  const [problem, setProblem] = props.store.local<string | undefined>(props.item().id, "retryProblem", undefined);

  function retry() {
    setBusy(true);
    setProblem(undefined);
    props.store
      .retry()
      .catch((error: unknown) => setProblem(messageOf(error)))
      .finally(() => setBusy(false));
  }

  return (
    <>
      <p class="notice" classList={{ "notice-error": body().kind === "error" }}>
        <ChatIcon name="info" />
        <span>
          <For each={body().text.split(LINK)}>
            {(part, index) =>
              index() % 2 === 1 ? (
                <a
                  href={part}
                  onClick={(event) => {
                    event.preventDefault();
                    openUrl(part);
                  }}
                >
                  {part}
                </a>
              ) : (
                part
              )
            }
          </For>
        </span>
      </p>
      <Show when={offersRetry()}>
        <div class="notice-retry">
          <Button size="sm" disabled={busy()} onClick={retry}>
            Retry
          </Button>
          <Show when={problem()}>
            {(text) => (
              <span class="notice-error" role="alert">
                {text()}
              </span>
            )}
          </Show>
        </div>
      </Show>
    </>
  );
}
