import { AfterMergeCard } from "../../landing/AfterMergeCard";
import { bodyOf, type ItemProps } from "./shared";

export function AfterMergeSuggested(props: ItemProps) {
  const body = bodyOf(props.item, "after_merge_card");
  return (
    <AfterMergeCard
      suggestionId={body().suggestion_id}
      command={body().command}
      status={body().status}
      keep={(key, initial) => props.store.local(props.item().id, key, initial)}
    />
  );
}
