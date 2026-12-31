import { createSignal, For, Show } from "solid-js";
import { copyText } from "../chat/CodeBlock";
import { ChatIcon } from "../chat/icons";
import { count } from "../flows/losses";
import type { CheckLine } from "../protocol/CheckLine";
import { useNow } from "../state/clock";
import { Alert } from "../ui/Alert";
import { Icon } from "../ui/Icon";
import { type Checked, problems, unknowns } from "./checkUps";
import { dayAndTime } from "./words";
import "./checkUps.css";

/** What a check of a device found: what to fix, what is not known, and the rest behind a click. */
export function CheckList(props: { checked: Checked; on: boolean }) {
  const now = useNow();
  const [open, setOpen] = createSignal(false);
  const fine = () => props.checked.last?.lines.filter((line) => line.state === "fine") ?? [];
  return (
    <div class="check-list">
      <Show
        when={props.checked.last}
        fallback={
          <Show when={props.checked.busy}>
            <p class="device-quiet">Checking tools, sign-ins, disk and sleep</p>
          </Show>
        }
      >
        {(last) => (
          <>
            <Show when={!props.on}>
              <p class="device-quiet check-when">Last checked {dayAndTime(last().checked_ms, now())}</p>
            </Show>
            <For each={[...problems(last()), ...unknowns(last())]}>{(line) => <Wrong line={line} />}</For>
            <Show when={fine().length > 0}>
              <button type="button" class="check-fold ui-row" aria-expanded={open()} onClick={() => setOpen(!open())}>
                <Icon name="right" />
                {count(fine().length, "thing")} {fine().length === 1 ? "is" : "are"} fine
              </button>
              <Show when={open()}>
                <For each={fine()}>
                  {(line) => (
                    <div class="check-fine ui-row">
                      <ChatIcon name="check" />
                      <span>{line.what}</span>
                      <span class="check-says">{line.says}</span>
                    </div>
                  )}
                </For>
              </Show>
            </Show>
          </>
        )}
      </Show>
      <Alert class="send-problem" text={props.checked.problem} />
    </div>
  );
}

function Wrong(props: { line: CheckLine }) {
  let button!: HTMLButtonElement;
  return (
    <div class="check-line" data-state={props.line.state}>
      <ChatIcon name={props.line.state === "problem" ? "warn" : "question"} />
      <div class="ui-grow">
        <p>{props.line.says}</p>
        <p class="check-todo">
          {props.line.todo} <Show when={props.line.command}>{(command) => <code>{command()}</code>}</Show>
        </p>
      </div>
      <Show when={props.line.command}>
        {(command) => (
          <button ref={button} type="button" class="check-copy" aria-label={`Copy ${command()}`} onClick={() => void copyText(command(), button)}>
            Copy
          </button>
        )}
      </Show>
    </div>
  );
}
