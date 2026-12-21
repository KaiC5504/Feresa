import { createMemo } from "solid-js";
import { BatchCard } from "../../drafts/BatchCard";
import { useDraftsEnv } from "../../drafts/context";
import { bodyOf, type ItemProps } from "./shared";

export function IssueBatch(props: ItemProps) {
  const body = bodyOf(props.item, "issue_batch");
  const env = useDraftsEnv();
  const projectId = createMemo(() => {
    const sessionId = props.store.thread()?.session_id;
    return env.sessions().find((s) => s.id === sessionId)?.project_id;
  });
  return (
    <BatchCard
      issues={body().issues}
      reason={body().reason}
      status={body().status}
      projectId={projectId()}
      unticked={props.store.local<number[]>(props.item().id, "unticked", [])}
      problem={props.store.local<string | undefined>(props.item().id, "problem", undefined)}
    />
  );
}
