import { type Component, createMemo } from "solid-js";
import { Dynamic } from "solid-js/web";
import type { ItemBody } from "../../protocol/ItemBody";
import type { ThreadStore } from "../threadStore";
import { AfterMergeSuggested } from "./AfterMergeSuggested";
import { Approval, PlanProposal } from "./Asks";
import { AssistantText } from "./AssistantText";
import { DeleteAsk } from "./DeleteAsk";
import "./items.css";
import { IssueBatch } from "./IssueBatch";
import { IssueDraft } from "./IssueDraft";
import { Notice } from "./Notice";
import { Other } from "./Other";
import { ProjectProposed } from "./ProjectProposed";
import { Question } from "./Question";
import { SafeToRemove } from "./SafeToRemove";
import type { ItemProps } from "./shared";
import { SkillProposed } from "./SkillProposed";
import { Subagent } from "./Subagent";
import { Thinking } from "./Thinking";
import { Todo } from "./Todo";
import { ToolStep } from "./ToolStep";
import { UserMessage } from "./UserMessage";

const views: Record<ItemBody["type"], Component<ItemProps>> = {
  user_message: UserMessage,
  assistant_text: AssistantText,
  thinking: Thinking,
  tool_step: ToolStep,
  approval: Approval,
  question: Question,
  plan_proposal: PlanProposal,
  todo: Todo,
  subagent: Subagent,
  notice: Notice,
  issue_draft: IssueDraft,
  issue_batch: IssueBatch,
  skill_card: SkillProposed,
  project_card: ProjectProposed,
  after_merge_card: AfterMergeSuggested,
  safe_to_remove: SafeToRemove,
  delete_ask: DeleteAsk,
  other: Other,
};

export function ItemView(props: { id: string; store: ThreadStore }) {
  const item = props.store.item(props.id);
  const view = createMemo(() => views[item().body.type] ?? Other);
  return <Dynamic component={view()} item={item} store={props.store} />;
}
