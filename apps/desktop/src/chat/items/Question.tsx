import { For, Index, Show } from "solid-js";
import { useIsHere } from "../../devices/context";
import type { QuestionPrompt } from "../../protocol/QuestionPrompt";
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
        <p class="question-title in-row">
          <Show when={answered()}>
            <ChatIcon name="check" />
          </Show>
          {title()}
        </p>
        <Show when={answered()} fallback={<For each={body().prompts}>{(prompt) => <p class="question-asked">{prompt.question}</p>}</For>}>
          <div class="question-answers">
            <Index each={body().prompts}>
              {(prompt, i) => <Answer {...props} prompt={prompt()} index={i} answer={answers()[i] ?? []} />}
            </Index>
          </div>
        </Show>
      </div>
    </Show>
  );
}

/** One line, the question's topic and its answer; the question itself unfolds under it. */
function Answer(props: ItemProps & { prompt: QuestionPrompt; index: number; answer: string[] }) {
  const [open, setOpen] = props.store.local(props.item().id, `asked-${props.index}`, false);
  let topic!: HTMLButtonElement;
  const toggle = (event: MouseEvent) => {
    // Letting go after selecting the answer's text is a click too.
    const selecting = !topic.contains(event.target as Node) && getSelection()?.isCollapsed === false;
    if (!selecting) setOpen((now) => !now);
  };
  return (
    <>
      <div class="question-line" onClick={toggle}>
        <button ref={topic} type="button" class="question-topic" aria-expanded={open()}>
          <ChatIcon name="chevron" class="fold-chevron" />
          <span>{props.prompt.header || "Question"}</span>
        </button>
        <span class="question-answer" classList={{ "question-skipped": props.answer.length === 0 }}>
          {props.answer.map((answer) => labelOf(answer).text).join(", ") || "Skipped"}
        </span>
      </div>
      <Show when={open()}>
        <p class="question-asked">{props.prompt.question}</p>
      </Show>
    </>
  );
}
