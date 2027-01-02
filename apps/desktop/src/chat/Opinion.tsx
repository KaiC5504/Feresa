import { Show } from "solid-js";
import type { OutsideOpinion } from "../protocol/OutsideOpinion";
import type { OutsideVerdict } from "../protocol/OutsideVerdict";
import { ClaudeMark } from "./ClaudeMark";
import "./Opinion.css";

const verdicts: Record<OutsideVerdict, string> = { looks_fine: "looks fine", not_sure: "not sure", dont_allow: "don't allow it" };

/** What a separate Claude said when it was asked whether something is safe. The box around it is the caller's. */
export function Opinion(props: { opinion: Pick<OutsideOpinion, "verdict" | "why"> & Partial<OutsideOpinion> }) {
  return (
    <>
      <p class={`opinion-verdict ui-row opinion-${props.opinion.verdict}`}>
        <ClaudeMark />
        <b>Claude: {verdicts[props.opinion.verdict]}</b>
      </p>
      <p>{props.opinion.why}</p>
      <Show when={props.opinion.does}>{(does) => <p>{does()}</p>}</Show>
      <p class="opinion-foot">Claude can be wrong. You decide.</p>
    </>
  );
}
