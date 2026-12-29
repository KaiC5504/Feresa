import { count } from "../flows/losses";
import type { SkillFinding } from "../protocol/SkillFinding";
import type { SkillProposal } from "../protocol/SkillProposal";
import type { SkillVerdict } from "../protocol/SkillVerdict";

export type Sign = SkillFinding & { by: "Reviewer" | "Feresa's scan" };

/** What the reviewer found, then the warning signs of Feresa's own scan. */
export function signsOf(skill: SkillProposal): Sign[] {
  const found = skill.review.type === "done" ? skill.review.findings : [];
  return [
    ...found.map((sign): Sign => ({ ...sign, by: "Reviewer" })),
    ...skill.signs.map((sign): Sign => ({ ...sign, by: "Feresa's scan" })),
  ];
}

export const verdictWord: Record<SkillVerdict, string> = {
  good: "Good to approve",
  look_closer: "Look closer",
  do_not_approve: "Do not approve",
};

export function countWords(skill: SkillProposal): string {
  if (skill.approval === undefined) return count(skill.files.length, "file");
  const changed = skill.files.filter((file) => file.change !== undefined).length;
  return `${changed} of ${count(skill.files.length, "file")} changed`;
}
