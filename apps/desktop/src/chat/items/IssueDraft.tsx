import { useDraftsEnv } from "../../drafts/context";
import { DraftCard } from "../../drafts/DraftCard";
import { bodyOf, foldState, type ItemProps } from "./shared";

export function IssueDraft(props: ItemProps) {
  const body = bodyOf(props.item, "issue_draft");
  const env = useDraftsEnv();
  return (
    <DraftCard
      draftId={body().draft_id}
      title={body().title}
      status={body().status}
      onOpenIssue={(link) => env.openIssue(link)}
      open={foldState(props)}
    />
  );
}
