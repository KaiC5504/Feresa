import { createSignal, For, type JSX, Match, Show, Switch } from "solid-js";
import { ClaudeMark } from "../chat/ClaudeMark";
import { openLink } from "../chat/links";
import { count } from "../flows/losses";
import { Menu, type Point, pointAt } from "../flows/Menu";
import type { OutsideChoice } from "../protocol/OutsideChoice";
import type { OutsideOpinion } from "../protocol/OutsideOpinion";
import type { OutsideRow } from "../protocol/OutsideRow";
import type { OutsideVerdict } from "../protocol/OutsideVerdict";
import { createAsk } from "../state/ask";
import { Alert } from "../ui/Alert";
import { BY_OUTSIDER } from "./format";
import { GhIcon } from "./icons";
import { BODY, focusIfLost, type ItemTools } from "./itemTools";
import { GhButton } from "./parts";
import type { Written } from "./TextBody";

/** What the owner says about one text by an outsider, and whether it is folded. Of any other text it says nothing. */
export function createOutsideText(props: { text: Written; tools: ItemTools }) {
  const [open, setOpen] = createSignal(false);
  const allowing = createAsk();
  let answer: HTMLButtonElement | undefined;
  let claude: HTMLButtonElement | undefined;

  const outside = () => props.text.around.outside;
  const waits = () => outside()?.state === "waiting";
  const shady = () => waits() && outside()!.signs.length > 0;
  const asked = () => {
    const now = outside();
    return now && props.tools.asked(props.text.id, now);
  };
  return {
    outside,
    waits,
    shady,
    asked,
    opinion: () => asked()?.opinion ?? outside()?.opinion,
    text: () => props.text,
    tools: props.tools,
    open,
    setOpen,
    unfolded: () => !shady() || open() || props.tools.editing(props.text.id) !== undefined,
    allowing,
    allow: (choice: OutsideChoice) =>
      void allowing.run(() => props.tools.allow(props.text.id, outside()!, choice)).then(() => focusIfLost(answer)),
    ask: () =>
      void props.tools.askClaude(props.text.id, outside()!).then(() => {
        // Up to a minute later, the page may be scrolled somewhere else.
        if (document.activeElement === document.body) claude?.focus({ preventScroll: true });
      }),
    /** The button that says what agents may read, or takes that back: whichever stands there now. */
    onAnswer: (button: HTMLButtonElement) => (answer = button),
    onClaude: (button: HTMLButtonElement) => (claude = button),
  };
}

type OutsideText = ReturnType<typeof createOutsideText>;

function AskClaude(props: { text: OutsideText }) {
  const going = () => props.text.asked()?.going === true;
  return (
    <GhButton disabled={going()} ref={props.text.onClaude} onClick={props.text.ask}>
      <ClaudeMark />
      {going() ? "Claude is reading…" : props.text.opinion() === undefined ? "Ask Claude" : "Ask again"}
    </GhButton>
  );
}

function Allow(props: { text: OutsideText }) {
  const [at, setAt] = createSignal<Point>();
  const busy = () => props.text.allowing.busy();
  return (
    <>
      <span class="gh-split" role="group" aria-label="Let agents read it">
        <button ref={props.text.onAnswer} type="button" disabled={busy()} onClick={() => props.text.allow("text")}>
          Let agents read it
        </button>
        <button
          type="button"
          class="ui-center"
          disabled={busy()}
          aria-label="What agents may read"
          title="What agents may read"
          aria-haspopup="menu"
          aria-expanded={at() !== undefined}
          onClick={(event) => setAt(pointAt(event.currentTarget))}
        >
          <GhIcon name="down" />
        </button>
      </span>
      <Show when={at()}>
        {(point) => (
          <Menu
            at={point()}
            stacked
            label="What agents may read"
            entries={[
              { label: "Only this text", detail: "If it is edited, it waits again", onSelect: () => props.text.allow("text") },
              // GitHub gives the texts of every deleted account to this one name.
              ...(props.text.text().author === "ghost"
                ? []
                : [{ label: `Everything by ${props.text.text().author}`, detail: `In ${props.text.tools.repo()}. Shady text still waits`, onSelect: () => props.text.allow("person") }]),
            ]}
            onClose={() => setAt()}
          />
        )}
      </Show>
    </>
  );
}

/** Whether agents can read the text, with the buttons that change it. A shady one says so in its note. */
export function OutsideMark(props: { text: OutsideText }) {
  return (
    <Show when={props.text.outside()}>
      {(outside) => (
        <span class="gh-outside ui-inline">
          {/* Always there, as a screen reader announces only what changes inside it. */}
          <span class="gh-outside-state ui-inline" role="status">
            <Show when={!props.text.shady()}>
              <GhIcon name={props.text.waits() ? "lock" : "check"} />
              {props.text.waits() ? "Agents can't read this" : "Agents can read this"}
            </Show>
          </span>
          <Switch>
            <Match when={!props.text.waits()}>
              <GhButton
                kind="ghost"
                ref={props.text.onAnswer}
                disabled={props.text.allowing.busy()}
                title={outside().by_person ? `You allowed everything by ${props.text.text().author}. This takes all of it back` : undefined}
                onClick={() => props.text.allow("nothing")}
              >
                Undo
              </GhButton>
            </Match>
            <Match when={!props.text.shady()}>
              <AskClaude text={props.text} />
              <Allow text={props.text} />
            </Match>
          </Switch>
        </span>
      )}
    </Show>
  );
}

/** Why a text looks shady, and what to do about it. */
function Shady(props: { text: OutsideText }) {
  const around = () => props.text.text().around;
  const isBody = () => props.text.text().id === BODY;
  return (
    <div class="gh-why">
      <p class="gh-why-title ui-row">
        <GhIcon name="flag" />
        Looks shady. Agents can't read this.
      </p>
      <ul>
        <For each={props.text.outside()?.signs}>{(sign) => <li>{sign}</li>}</For>
      </ul>
      <div class="gh-why-acts ui-row">
        <Show when={around().can_delete}>
          <GhButton icon="bin" onClick={() => props.text.tools.askDelete(props.text.text().id)}>Delete</GhButton>
        </Show>
        <Show when={around().url}>
          {(url) => (
            <GhButton icon="ext" title="Opens it on GitHub, where Report content is in its menu" onClick={() => openLink(url())}>
              Report on GitHub
            </GhButton>
          )}
        </Show>
        <AskClaude text={props.text} />
        <GhButton
          kind="ghost"
          expanded={props.text.open()}
          ref={(button) => isBody() && props.text.tools.onUnfoldBody(button)}
          onClick={() => props.text.setOpen(!props.text.open())}
        >
          {props.text.open() ? "Hide" : "Show"} the {isBody() ? "description" : "comment"}
        </GhButton>
        <span class="gh-space" />
        <GhButton kind="ghost" ref={props.text.onAnswer} disabled={props.text.allowing.busy()} onClick={() => props.text.allow("text")}>
          It's safe
        </GhButton>
      </div>
    </div>
  );
}

const verdicts: Record<OutsideVerdict, string> = { looks_fine: "looks fine", not_sure: "not sure", dont_allow: "don't allow it" };

function Opinion(props: { opinion: OutsideOpinion }) {
  return (
    <div class="gh-opinion">
      <p class={`gh-opinion-verdict ui-row gh-opinion-${props.opinion.verdict}`}>
        <ClaudeMark />
        <b>Claude: {verdicts[props.opinion.verdict]}</b>
      </p>
      <p>{props.opinion.why}</p>
      <Show when={props.opinion.does}>{(does) => <p>{does()}</p>}</Show>
      <p class="gh-opinion-foot">Claude can be wrong. You decide.</p>
    </div>
  );
}

/** Between a text's head and the text: what is shady about it, what Claude said of it and what went wrong. */
export function OutsideNote(props: { text: OutsideText }) {
  return (
    <Show when={props.text.outside()}>
      <Show when={props.text.shady()}>
        <Shady text={props.text} />
      </Show>
      <div aria-live="polite">
        <Show when={props.text.waits() && props.text.opinion()}>{(opinion) => <Opinion opinion={opinion()} />}</Show>
      </div>
      <Alert class="gh-error gh-outside-problem" text={props.text.allowing.problem() ?? (props.text.waits() && props.text.asked()?.problem)} />
    </Show>
  );
}

export const ByOutsider = (): JSX.Element => (
  <span class="gh-by-outsider ui-inline">
    <GhIcon name="lock" />
    {BY_OUTSIDER}
  </span>
);

/** What agents cannot read of an item, in its row of a list. */
export function OutsideRowMark(props: { outside: OutsideRow }) {
  const words = () =>
    [props.outside.description && BY_OUTSIDER, props.outside.comments > 0 && count(props.outside.comments, "outside comment")].filter(Boolean).join(" · ");
  return (
    <Show
      when={props.outside.shady}
      fallback={
        <span class="gh-row-outside ui-inline">
          <GhIcon name="lock" />
          {words()}
        </span>
      }
    >
      <span class="gh-row-outside gh-row-shady ui-inline">
        <GhIcon name="flag" />
        Looks shady
      </span>
    </Show>
  );
}
