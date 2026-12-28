import { createMemo } from "solid-js";
import { BatchCard } from "../../drafts/BatchCard";
import { useMoves } from "../../devices/context";
import { useDraftsEnv } from "../../drafts/context";
import { bodyOf, type ItemProps } from "./shared";

export function IssueBatch(props: ItemProps) {
  const body = bodyOf(props.item, "issue_batch");
  const env = useDraftsEnv();
  const moves = useMoves();
  const projectId = createMemo(() => {
    const sessionId = props.store.thread()?.session_id;
    return env.sessions().find((s) => s.id === sessionId)?.project_id;
  });
  return (
    <BatchCard
      issues={body().issues}
      kept={body().kept}
      reason={body().reason}
      status={body().status}
      projectId={projectId()}
      isAfar={moves.afar(props.store.thread()?.id ?? "") !== undefined}
      unticked={props.store.local<number[]>(props.item().id, "unticked", [])}
      problem={props.store.local<string | undefined>(props.item().id, "problem", undefined)}
    />
  );
}
