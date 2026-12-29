import { ProjectCard } from "../../projects/ProjectCard";
import { bodyOf, type ItemProps } from "./shared";

export function ProjectProposed(props: ItemProps) {
  const body = bodyOf(props.item, "project_card");
  return (
    <ProjectCard
      proposalId={body().proposal_id}
      name={body().name}
      status={body().status}
      running={props.store.running()}
      keep={(key, initial) => props.store.local(props.item().id, key, initial)}
    />
  );
}
