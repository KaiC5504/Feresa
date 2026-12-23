import { Index, Show } from "solid-js";
import { useIsHere } from "../../devices/context";
import { ChatIcon } from "../icons";
import { answersOf, labelOf, questionState } from "../questionState";
import { bodyOf, type ItemProps, NOT_ANSWERED } from "./shared";

/** What came of a question. While it waits for an answer, it is asked in the message box's place. */
export function Question(props: ItemProps) {
  const body = bodyOf(props.item, "question");
  const state = questionState(props.store, props.item().id);
  const here = useIsHere(props.store);
  const [sent] = state.sent;
  const answers = () => body().answers ?? (body().state === "pending" && sent() ? answersOf(state, body().prompts) : []);
  const answered = () => answers().some((answer) => answer.length > 0);
  const closed = () => body().state === "denied" || (body().state === "pending" && sent() && !answered());
  const title = () => {
    if (answered()) return "Answered";
    if (body().state === "expired") return "No longer needed";
    return here() ? "Waiting for your answer" : NOT_ANSWERED;
  };
  return (
    <Show when={!closed()} fallback={<p class="question-closed">You closed the questions without answering.</p>}>
      <div class="question">
        <p class="question-title">
          <Show when={answered()}>
            <ChatIcon name="check" />
          </Show>
          {title()}
        </p>
        <dl class="question-answers">
          <Index each={body().prompts}>
            {(prompt, i) => (
              <>
                <dt>{prompt().question}</dt>
                <Show when={answered()}>
                  <dd classList={{ "question-skipped": !answers()[i]?.length }}>
                    {(answers()[i] ?? []).map((answer) => labelOf(answer).text).join(", ") || "Skipped"}
                  </dd>
                </Show>
              </>
            )}
          </Index>
        </dl>
      </div>
    </Show>
  );
}
