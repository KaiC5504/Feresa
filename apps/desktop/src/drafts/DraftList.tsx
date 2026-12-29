import { createMemo, For, Show } from "solid-js";
import { useConnection } from "../client/connection";
import type { GithubLink } from "../protocol/GithubLink";
import { Button } from "../ui/Button";
import { DraftCard } from "./DraftCard";
import { draftsOf } from "./draftsStore";
import "./drafts.css";

/**
 * The project's open drafts, each the chat's card; one posted or discarded here stays in place to
 * show it, while one still open that left with its session goes.
 */
export function DraftList(props: { projectId: string; onOpenIssue(link: GithubLink): void }) {
  const drafts = draftsOf(useConnection());
  let shownFor = props.projectId;
  let shown: string[] = [];
  const ids = createMemo(() => {
    const open = drafts.open(props.projectId);
    if (shownFor !== props.projectId) {
      shownFor = props.projectId;
      shown = [];
    }
    if (open === undefined) return shown;
    const openIds = open.map((draft) => draft.id);
    const left = shown.filter((id) => {
      const entry = drafts.entry(id);
      return entry.state === "ready" && entry.value.state === "draft" && !openIds.includes(id);
    });
    const fresh = openIds.filter((id) => !shown.includes(id));
    if (fresh.length > 0 || left.length > 0) shown = [...shown.filter((id) => !left.includes(id)), ...fresh];
    return shown;
  });
  const titleOf = (id: string) => {
    const entry = drafts.entry(id);
    return entry.state === "ready" ? entry.value.title : "";
  };

  return (
    <>
      <Show when={drafts.listProblem(props.projectId)}>
        {(problem) => (
          <div class="draft-list-problem in-row" role="status">
            <span>{problem()}</span>
            <Button size="sm" onClick={() => drafts.reloadList(props.projectId)}>
              Retry
            </Button>
          </div>
        )}
      </Show>
      <Show when={ids().length > 0}>
        <section class="draft-list in-stack" aria-label="Drafts">
          <h2 class="draft-list-head caps">Drafts</h2>
          <For each={ids()}>
            {(id) => <DraftCard draftId={id} title={titleOf(id)} status="done" onOpenIssue={props.onOpenIssue} />}
          </For>
        </section>
      </Show>
    </>
  );
}
