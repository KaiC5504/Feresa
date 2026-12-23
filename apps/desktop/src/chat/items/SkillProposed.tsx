import { SkillCard } from "../../skills/SkillCard";
import { bodyOf, type ItemProps } from "./shared";

export function SkillProposed(props: ItemProps) {
  const body = bodyOf(props.item, "skill_card");
  return (
    <SkillCard
      skillId={body().skill_id}
      name={body().name}
      status={body().status}
      keep={(key, initial) => props.store.local(props.item().id, key, initial)}
    />
  );
}
