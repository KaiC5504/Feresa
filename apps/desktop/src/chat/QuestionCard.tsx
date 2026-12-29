import { createEffect, createMemo, For, Index, onCleanup, onMount, Show } from "solid-js";
import type { Question } from "../protocol/Question";
import { prefersReducedMotion } from "../shell/panelMotion";
import { Button } from "../ui/Button";
import { listen } from "../ui/listen";
import { ChatIcon, type ChatIconName } from "./icons";
import { NOT_SENT } from "./items/shared";
import "./QuestionCard.css";
import "./Queue.css";
import { answersOf, dropAnswers, keepAnswers, labelOf, questionState } from "./questionState";
import type { ThreadStore } from "./threadStore";

/** How long a pick shows before the card moves on by itself. */
const MOVE_ON_MS = 260;
/** Keys typed as the card comes up were meant for the message box. */
const SETTLE_MS = 400;
const EASE = "cubic-bezier(0.22, 1, 0.36, 1)";

/** The text inside the fence a preview may come in. */
const unfenced = (preview: string) => preview.replace(/^\s*```[^\n]*\n([\s\S]*?)\n?```\s*$/, "$1");

/** A question of Claude's in the message box's place, one prompt at a time; folded, the box comes back under it. */
export function QuestionCard(props: { store: ThreadStore; id: string }) {
  const store = props.store;
  const id = props.id;
  const item = store.item(id);
  const prompts = () => (item().body as Question & { type: "question" }).prompts;
  const state = questionState(store, id);
  const [step, setStep] = state.step;
  const [picked, setPicked] = state.picked;
  const [typed, setTyped] = state.typed;
  const [folded, setFolded] = state.folded;
  const [failed, setFailed] = state.failed;
  const prompt = createMemo(() => prompts()[step()]!);
  const many = () => prompts().length > 1;
  const last = () => step() === prompts().length - 1;
  const answers = createMemo(() => answersOf(state, prompts()));
  const answered = () => (answers()[step()]?.length ?? 0) > 0;

  let card!: HTMLElement;
  let wrap: HTMLDivElement | undefined;
  let own: HTMLInputElement | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(timer));
  createEffect(() => keepAnswers(id, { step: step(), picked: picked(), typed: typed() }));
  // Answered here, or on another device.
  onCleanup(() => (item().body as Question).state !== "pending" && dropAnswers(id));
  const shownAt = performance.now();

  const set = <T,>(list: T[], at: number, value: T) => {
    const next = [...list];
    next[at] = value;
    return next;
  };

  function send(what: string[][]) {
    clearTimeout(timer);
    setFailed(false);
    state.sent[1](true);
    store.answerQuestion(id, what).then(
      () => dropAnswers(id),
      () => {
        state.sent[1](false);
        setFailed(true);
      },
    );
  }
  function closeUnanswered() {
    setPicked([]);
    setTyped([]);
    send(prompts().map(() => []));
  }

  function go(to: number) {
    clearTimeout(timer);
    if (to < 0 || to >= prompts().length || to === step()) return;
    const from = wrap?.offsetHeight;
    const side = Math.sign(to - step());
    const inside = card.contains(document.activeElement);
    setStep(to);
    // The control that had the keyboard went with the last prompt.
    if (inside) card.focus({ preventScroll: true });
    if (wrap === undefined || from === undefined || prefersReducedMotion()) return;
    const now = wrap.offsetHeight;
    if (now !== from) wrap.animate?.({ height: [`${from}px`, `${now}px`] }, { duration: 300, easing: EASE });
    wrap.firstElementChild?.animate?.(
      { transform: [`translateX(${side * 36}px)`, "none"], opacity: [0, 1] },
      { duration: 300, easing: EASE },
    );
  }
  function forward() {
    if (last()) send(answers());
    else go(step() + 1);
  }
  function next() {
    if (answered()) forward();
  }
  function skip() {
    setPicked((all) => set(all, step(), []));
    setTyped((all) => set(all, step(), ""));
    forward();
  }
  function pick(at: number) {
    const now = prompt();
    const label = now.options[at]?.label;
    if (label === undefined) return;
    clearTimeout(timer);
    if (now.multi_select) {
      const had = picked()[step()] ?? [];
      setPicked((all) => set(all, step(), had.includes(label) ? had.filter((l) => l !== label) : [...had, label]));
      return;
    }
    setPicked((all) => set(all, step(), [label]));
    setTyped((all) => set(all, step(), ""));
    if (own !== undefined) own.value = "";
    // With previews, the owner is still comparing them.
    if (!now.options.some((option) => option.preview)) timer = setTimeout(forward, MOVE_ON_MS);
  }
  function type(text: string) {
    clearTimeout(timer);
    setTyped((all) => set(all, step(), text));
    if (text.trim() !== "" && !prompt().multi_select) setPicked((all) => set(all, step(), []));
  }
  function fold(shut: boolean) {
    clearTimeout(timer);
    setFolded(shut);
    if (shut) card.closest(".chat-view")?.querySelector<HTMLElement>(".composer-input")?.focus();
    else card.focus({ preventScroll: true });
  }

  function onKeyDown(event: KeyboardEvent) {
    if (folded() || event.defaultPrevented || event.ctrlKey || event.altKey || event.metaKey) return;
    if (card.closest("[inert], .chat-coming, .chat-behind") !== null || card.checkVisibility?.() === false) return;
    const at = document.activeElement;
    if (at !== document.body && !card.contains(at)) return;
    const typing = at instanceof HTMLInputElement;
    const early = performance.now() - shownAt < SETTLE_MS;
    if (event.key === "Escape") {
      event.preventDefault();
      return fold(true);
    }
    if (event.key === "Enter") {
      if (event.isComposing) return;
      const pressesButton = at instanceof HTMLButtonElement && at.getAttribute("aria-checked") !== "true";
      if (pressesButton) return;
      event.preventDefault();
      if (!early) next();
      return;
    }
    if (typing) return;
    if (/^[1-9]$/.test(event.key)) {
      event.preventDefault();
      if (!early) pick(Number(event.key) - 1);
    } else if (event.key === "ArrowLeft") go(step() - 1);
    else if (event.key === "ArrowRight") go(step() + 1);
    else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      const options = [...card.querySelectorAll<HTMLElement>(".question-option")];
      if (options.length === 0) return;
      event.preventDefault();
      const now = options.indexOf(at as HTMLElement);
      const down = event.key === "ArrowDown";
      const to = now < 0 ? (down ? 0 : options.length - 1) : now + (down ? 1 : -1);
      options[(to + options.length) % options.length]?.focus();
    }
  }
  listen(document, "keydown", onKeyDown);

  onMount(() => {
    // The box it takes the place of gives it the keyboard, and so does nothing at all.
    const at = document.activeElement;
    if (!folded() && (at === document.body || at?.matches(".composer-input"))) card.focus({ preventScroll: true });
  });

  const control = (label: string, icon: ChatIconName, onClick: () => void, disabled = false) => (
    <button type="button" class="chat-tool" aria-label={label} disabled={disabled} onClick={onClick}>
      <ChatIcon name={icon} />
    </button>
  );
  const isPicked = (label: string) => picked()[step()]?.includes(label) ?? false;

  return (
    <section class="question-card calm" tabindex="-1" aria-label="Claude is asking" ref={card} data-folded={folded() ? "" : undefined}>
      <div
        class="question-head"
        onClick={(event) => {
          if (folded() && !(event.target as Element).closest("button")) fold(false);
        }}
      >
        <svg class="question-moon" viewBox="0 0 16 16" aria-hidden="true">
          <path d="M9.8 1.6A6.6 6.6 0 1 0 14.4 10.4A5.6 5.6 0 0 1 9.8 1.6Z" />
        </svg>
        <p class="question-text">
          {prompt().question}
          <Show when={prompt().multi_select}>
            <span class="question-hint">Pick any</span>
          </Show>
        </p>
        <Show when={many()}>
          <span class="question-of">
            {step() + 1} of {prompts().length}
          </span>
        </Show>
        <div class="question-controls in-row">
          <Show when={many() && !folded()}>
            {control("Previous question", "left", () => go(step() - 1), step() === 0)}
            {control("Next question", "chevron", () => go(step() + 1), last())}
          </Show>
          <button
            type="button"
            class="chat-tool question-fold"
            aria-label={folded() ? "Open" : "Fold away"}
            aria-expanded={!folded()}
            title={folded() ? undefined : "Esc"}
            onClick={() => fold(!folded())}
          >
            <ChatIcon name="chev-d" class="calm" />
          </button>
          {control("Close without answering", "close", closeUnanswered)}
        </div>
      </div>
      <Show when={!folded()}>
        <div class="question-body" ref={wrap}>
          <For each={[step()]}>
            {(at) => (
              <div class="question-in in-stack">
                <div
                  class="question-options in-stack"
                  role={prompt().multi_select ? "group" : "radiogroup"}
                  aria-label={prompt().question}
                >
                  <Index each={prompts()[at]!.options}>
                    {(option, i) => {
                      const label = () => labelOf(option().label);
                      return (
                        <button
                          type="button"
                          class="question-option calm"
                          role={prompts()[at]!.multi_select ? "checkbox" : "radio"}
                          aria-checked={isPicked(option().label)}
                          onClick={() => pick(i)}
                        >
                          <span class="question-badge round">
                            <Show
                              when={isPicked(option().label)}
                              fallback={prompts()[at]!.multi_select ? undefined : <span>{i + 1}</span>}
                            >
                              <ChatIcon name="check" />
                            </Show>
                          </span>
                          <span>
                            <b>{label().text}</b>
                            <Show when={option().description}>
                              <small>{option().description}</small>
                            </Show>
                          </span>
                          <Show when={label().recommended} fallback={<span />}>
                            <span class="question-recommended">Recommended</span>
                          </Show>
                          <Show when={option().preview}>
                            {(preview) => (
                              <span class="question-preview calm">
                                <span>
                                  <code>{unfenced(preview())}</code>
                                </span>
                              </span>
                            )}
                          </Show>
                        </button>
                      );
                    }}
                  </Index>
                </div>
                <label class="question-own" data-on={typed()[at]?.trim() ? "" : undefined}>
                  <ChatIcon name="edit" />
                  <input
                    ref={own}
                    type="text"
                    placeholder="Type your answer"
                    aria-label="Type your answer"
                    value={typed()[at] ?? ""}
                    onInput={(event) => type(event.currentTarget.value)}
                  />
                </label>
                <Show when={failed()}>
                  <p class="question-failed" role="alert">
                    {NOT_SENT}
                  </p>
                </Show>
                <div class="question-foot in-row">
                  <Show when={many()}>
                    <Button kind="ghost" disabled={at === 0} onClick={() => go(at - 1)}>
                      Back
                    </Button>
                  </Show>
                  <span class="question-gap" />
                  <Button onClick={skip}>Skip</Button>
                  <Button kind="primary" disabled={!answered()} onClick={next}>
                    {last() ? (many() ? "Send answers" : "Send answer") : "Next"}
                    <ChatIcon name="enter" />
                  </Button>
                </div>
              </div>
            )}
          </For>
        </div>
      </Show>
    </section>
  );
}
