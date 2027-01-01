import { createUniqueId, For, type JSX, onMount, Show } from "solid-js";
import { Markdown } from "../chat/Markdown";
import { type Appearance, FONTS, type Part, SIZES, stackOf, ZOOMS } from "../state/appearance";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";
import "./AppearancePage.css";

const NAMES: Record<Part, string> = { chat: "Chat", code: "Code", terminal: "Terminal" };
const LETTERS: Record<Part, string> = { chat: "Aa Gg 12", code: "{a1} =>", terminal: "{a1} =>" };

const REPLY = `**The export now keeps the order you see on screen.**

- It sorts by \`position\` before it writes the file.
- Rows without a position go last, 0O 1lI kept apart.

\`\`\`ts
export function inOrder(rows: Row[]) {
  // Rows without a place go last.
  return rows.sort((a, b) => a.position - b.position);
}
\`\`\`

I ran the 24 tests for it, and all of them passed.`;

/** The fonts, text sizes and zoom, each put to use at once, with a chat, code and a terminal to see them in. */
export function AppearancePage(props: { appearance: Appearance; onLeave(): void }) {
  const { look } = props.appearance;
  let page!: HTMLElement;
  onMount(() => page.focus({ preventScroll: true }));

  return (
    <section
      ref={page}
      class="look-page"
      aria-label="Appearance"
      tabindex="-1"
      onKeyDown={(event) => {
        if (event.key !== "Escape" || event.defaultPrevented) return;
        event.preventDefault();
        props.onLeave();
      }}
    >
      <div class="look-head ui-row">
        <h1 class="look-title">Appearance</h1>
        <Show when={!props.appearance.isUsual()}>
          <Button
            kind="ghost"
            size="sm"
            onClick={() => {
              props.appearance.reset();
              page.focus({ preventScroll: true });
            }}
          >
            Back to defaults
          </Button>
        </Show>
      </div>
      <div class="look-body">
        <div class="look-set">
          <section class="look-part">
            <div class="look-part-head ui-row">
              <h2>Zoom of the whole window</h2>
              <Stepper
                name="Zoom"
                hints={["Zoom out (Ctrl+-)", "Zoom in (Ctrl++)"]}
                value={`${Math.round(look().zoom * 100)} %`}
                isLeast={look().zoom === ZOOMS[0]}
                isMost={look().zoom === ZOOMS.at(-1)}
                onStep={(by) => props.appearance.zoom(by > 0 ? "in" : "out")}
              />
            </div>
          </section>
          <For each={["chat", "code", "terminal"] as const}>{(part) => <PartSettings part={part} appearance={props.appearance} />}</For>
        </div>
        <div class="look-preview ui-stack" role="group" aria-label="Preview">
          <div class="look-chat">
            <div class="user-bubble">Can you make the export keep the order of the rows?</div>
            <Markdown text={REPLY} done />
          </div>
          <pre class="look-terminal" aria-label="Terminal">
            {"PS D:\\orders> npm test\n"}
            <span>{" ✓"}</span>
            {" src/export.test.ts (24 tests) 318ms\n   Tests  24 passed (24)\nPS D:\\orders> "}
          </pre>
        </div>
      </div>
    </section>
  );
}

function PartSettings(props: { part: Part; appearance: Appearance }) {
  const now = () => props.appearance.look()[props.part];
  const name = createUniqueId();
  const title = createUniqueId();
  return (
    <section class="look-part">
      <div class="look-part-head ui-row">
        <h2 id={title}>{NAMES[props.part]}</h2>
        <Stepper
          name={`${NAMES[props.part]} text size`}
          hints={["Smaller", "Larger"]}
          value={`${now().size} px`}
          isLeast={now().size === SIZES[props.part].least}
          isMost={now().size === SIZES[props.part].most}
          onStep={(by) => props.appearance.stepSize(props.part, by)}
        />
      </div>
      <div class="look-fonts" role="radiogroup" aria-labelledby={title}>
        <For each={FONTS[props.part]}>
          {(font) => (
            <label class="look-font">
              <input
                type="radio"
                class="sr-only"
                name={name}
                aria-label={font}
                checked={now().font === font}
                onChange={() => props.appearance.setFont(props.part, font)}
              />
              <span class="look-letters" style={{ "font-family": stackOf(props.part, font) }} aria-hidden="true">
                {LETTERS[props.part]}
              </span>
              <span class="look-name">{font}</span>
            </label>
          )}
        </For>
      </div>
    </section>
  );
}

function Stepper(props: {
  name: string;
  hints: [string, string];
  value: string;
  isLeast: boolean;
  isMost: boolean;
  onStep(by: 1 | -1): void;
}): JSX.Element {
  // Not `disabled` at an end: that would drop the keyboard's place on the button just pressed.
  const button = (by: 1 | -1, isEnd: () => boolean) => (
    <button
      type="button"
      class="ui-center"
      aria-label={`${props.name}: ${by < 0 ? "smaller" : "larger"}`}
      title={props.hints[by < 0 ? 0 : 1]}
      aria-disabled={isEnd()}
      onClick={() => !isEnd() && props.onStep(by)}
    >
      <Icon name={by < 0 ? "minimize" : "plus"} />
    </button>
  );
  return (
    <div class="look-stepper ui-inline" role="group" aria-label={props.name}>
      {button(-1, () => props.isLeast)}
      <output>{props.value}</output>
      {button(1, () => props.isMost)}
    </div>
  );
}
