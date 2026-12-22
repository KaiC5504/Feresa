import { For, Index, Show } from "solid-js";
import { useIsHere } from "../../devices/context";
import { Button } from "../../ui/Button";
import { Card } from "../../ui/Card";
import { bodyOf, type ItemProps, NOT_ANSWERED, NOT_SENT } from "./shared";

export function Question(props: ItemProps) {
  const body = bodyOf(props.item, "question");
  const id = props.item().id;
  const [picked, setPicked] = props.store.local<string[][]>(id, "picked", []);
  const [free, setFree] = props.store.local<string[]>(id, "free", []);
  const [sent, setSent] = props.store.local(id, "sent", false);
  const [failed, setFailed] = props.store.local(id, "failed", false);
  const here = useIsHere(props.store);
  const unanswered = () => body().state === "pending" && !sent();
  const open = () => unanswered() && here();
  const outcome = () => (unanswered() ? NOT_ANSWERED : body().state === "expired" ? "No longer needed" : "Answered");

  const isPicked = (prompt: number, label: string) => picked()[prompt]?.includes(label) ?? false;
  const toggle = (prompt: number, label: string, multi: boolean) =>
    setPicked((all) => {
      const next = [...all];
      const now = next[prompt] ?? [];
      next[prompt] = multi ? (now.includes(label) ? now.filter((l) => l !== label) : [...now, label]) : [label];
      return next;
    });

  const answers = () =>
    body().prompts.map((prompt, i) => {
      const chosen = prompt.options.map((o) => o.label).filter((label) => isPicked(i, label));
      const own = free()[i]?.trim() ?? "";
      return own === "" ? chosen : [...chosen, own];
    });
  const ready = () => !answers().some((a) => a.length === 0);
  // A pick is the whole answer only when every question takes one pick and nothing is typed.
  const sendsOnPick = () => body().prompts.every((p) => !p.multi_select) && free().every((t) => !t?.trim());

  // Once answered, the core keeps the answers on the item, so they show after a restart too.
  const given = (prompt: number) => body().answers?.[prompt] ?? (sent() ? answers()[prompt] : undefined);
  const isChosen = (prompt: number, label: string) =>
    open() ? isPicked(prompt, label) : (given(prompt)?.includes(label) ?? false);
  /** What was typed for a prompt: the answer that is none of its options. */
  const typed = (prompt: number) => {
    const labels = body().prompts[prompt]?.options.map((o) => o.label) ?? [];
    return (given(prompt) ?? []).filter((answer) => !labels.includes(answer)).join("\n");
  };

  const send = () => {
    setSent(true);
    setFailed(false);
    props.store.answerQuestion(id, answers()).catch(() => {
      setSent(false);
      setFailed(true);
    });
  };

  return (
    <Card>
      <div class="ask">
        <Index each={body().prompts}>
          {(prompt, i) => (
            <fieldset class="ask-prompt" disabled={!open()}>
              <legend class="ask-header">
                {body().prompts.length > 1 ? `Question ${i + 1} of ${body().prompts.length}` : "Question"}
              </legend>
              <p class="ask-title">{prompt().question}</p>
              <div class="ask-options">
                <For each={prompt().options}>
                  {(option) => (
                    <button
                      type="button"
                      class="ask-option"
                      aria-pressed={isChosen(i, option.label)}
                      onClick={() => {
                        toggle(i, option.label, prompt().multi_select);
                        if (sendsOnPick() && ready()) send();
                      }}
                    >
                      <span class="ask-option-label">{option.label}</span>
                      <Show when={option.description}>
                        <span class="ask-option-desc">{option.description}</span>
                      </Show>
                    </button>
                  )}
                </For>
              </div>
              <Show
                when={open()}
                fallback={
                  <Show when={typed(i)}>
                    {(text) => (
                      <p class="ask-input ask-typed" aria-label="Your own answer">
                        {text()}
                      </p>
                    )}
                  </Show>
                }
              >
                <textarea
                  class="ask-input ask-free"
                  aria-label="Your own answer"
                  placeholder="Type your answer"
                  rows={1}
                  value={free()[i] ?? ""}
                  onInput={(event) => {
                    const value = event.currentTarget.value;
                    setFree((all) => {
                      const next = [...all];
                      next[i] = value;
                      return next;
                    });
                  }}
                  onKeyDown={(event) => {
                    // As in the message box: Enter sends, Shift+Enter starts a new line.
                    if (event.key !== "Enter" || event.shiftKey || event.isComposing) return;
                    event.preventDefault();
                    if (ready()) send();
                  }}
                />
              </Show>
            </fieldset>
          )}
        </Index>
        <Show
          when={open()}
          fallback={<p class="ask-outcome">{outcome()}</p>}
        >
          <Show when={failed()}>
            <p class="ask-failed">{NOT_SENT}</p>
          </Show>
          <Show when={!sendsOnPick() || failed()}>
            <div class="ask-buttons">
              <Button kind="primary" onClick={send} disabled={!ready()}>
                Send answers
              </Button>
            </div>
          </Show>
        </Show>
      </div>
    </Card>
  );
}
