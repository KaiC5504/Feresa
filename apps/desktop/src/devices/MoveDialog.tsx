import {
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  For,
  type JSX,
  Match,
  on,
  onCleanup,
  Show,
  Switch,
} from "solid-js";
import { ChatIcon, type ChatIconName } from "../chat/icons";
import { Dialog } from "../flows/Dialog";
import type { Device } from "../protocol/Device";
import type { MoveCheck } from "../protocol/MoveCheck";
import type { MoveRunning } from "../protocol/MoveRunning";
import type { RunningKind } from "../protocol/RunningKind";
import { messageOf } from "../state/app";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";
import { DevicePoint } from "./DevicePoint";
import { megabytes, runningLines, stopWords, waitWords } from "./words";
import "../chat/items/items.css";
import "./moves.css";

export type MoveAnswers = { device_id: string; running?: MoveRunning; project_folder?: string };

const icons: Record<RunningKind, ChatIconName> = {
  chat: "comment",
  question: "comment",
  background_agent: "agents",
  background_command: "terminal",
  terminal: "terminal",
  other_session: "comment",
};

/** Everything a move needs to know, on one page, before anything stops. */
export function MoveDialog(props: {
  title: string;
  project: string;
  devices: Device[];
  /** The device to start from, such as the one a failed move went to. */
  picked?: string;
  check(deviceId: string): Promise<MoveCheck>;
  onMove(answers: MoveAnswers): Promise<void>;
  onClose(): void;
}) {
  const [picked, setPicked] = createSignal(props.picked);
  const [check, setCheck] = createSignal<MoveCheck>();
  const [running, setRunning] = createSignal<MoveRunning>();
  const [folder, setFolder] = createSignal<string>();
  /** Why the device could not be asked. */
  const [unanswered, setUnanswered] = createSignal<string>();
  const [error, setError] = createSignal<string>();
  const [busy, setBusy] = createSignal(false);
  const folderId = createUniqueId();
  const device = createMemo(() => props.devices.find((d) => d.id === picked()));

  let options!: HTMLDivElement;
  let asked = 0;
  async function ask() {
    const deviceId = picked();
    const mine = ++asked;
    if (deviceId === undefined) return;
    setUnanswered();
    try {
      const found = await props.check(deviceId);
      if (mine === asked) setCheck(found);
    } catch (failure) {
      if (mine === asked) setUnanswered(messageOf(failure));
    }
  }
  onCleanup(() => (asked += 1));
  createEffect(
    on(picked, () => {
      setCheck();
      setError();
      setFolder();
      void ask();
    }),
  );

  const trouble = () => unanswered() ?? check()?.problem;
  function askAgain() {
    // The button goes while the answer is awaited; the device asked keeps the keyboard in the dialog.
    options.querySelector<HTMLElement>('[aria-pressed="true"]')?.focus();
    setCheck();
    void ask();
  }

  const wait = () => waitWords(check()?.running ?? []);
  const stop = () => stopWords(check()?.running ?? []);
  /** A choice the list no longer allows is no choice. */
  const choice = () => {
    const now = running();
    if (now === undefined) return undefined;
    return (now === "wait" ? wait() : stop()).possible ? now : undefined;
  };
  const folderShown = () => folder() ?? check()?.missing_project?.folder ?? "";
  const ready = () => {
    const found = check();
    if (busy() || !device()?.online || found === undefined || trouble() !== undefined) return false;
    if (found.running.length > 0 && choice() === undefined) return false;
    return found.missing_project === undefined || folderShown().trim() !== "";
  };

  async function move() {
    const found = check();
    const deviceId = picked();
    if (!ready() || found === undefined || deviceId === undefined) return;
    setBusy(true);
    setError();
    try {
      await props.onMove({
        device_id: deviceId,
        ...(found.running.length > 0 ? { running: choice()! } : {}),
        ...(found.missing_project === undefined ? {} : { project_folder: folderShown().trim() }),
      });
      props.onClose();
    } catch (failure) {
      setError(messageOf(failure));
      setBusy(false);
      // What it refused may be something that started since the list was read.
      void ask();
    }
  }

  const Choice = (option: { value: MoveRunning; title: string; words: { possible: boolean; text: string } }): JSX.Element => (
    <button
      type="button"
      class="ask-option"
      aria-pressed={choice() === option.value}
      disabled={!option.words.possible || busy()}
      onClick={() => setRunning(option.value)}
    >
      <span class="ask-option-label">{option.title}</span>
      <span class="ask-option-desc">{option.words.text}</span>
    </button>
  );

  return (
    <Dialog
      title={`Move “${props.title}”`}
      class="move-dialog"
      error={error()}
      busy={busy()}
      onClose={props.onClose}
      actions={
        <>
          <Button disabled={busy()} onClick={props.onClose}>
            Cancel
          </Button>
          <Button kind="primary" disabled={!ready()} onClick={() => void move()}>
            Move
          </Button>
        </>
      }
    >
      <div class="move-part">
        <div ref={options} class="move-options" role="group" aria-label="Move to">
          {/* By id: the whole list comes anew each time, and a rebuilt button would drop the focus. */}
          <For each={props.devices.map((d) => d.id)}>
            {(id) => {
              const option = createMemo<Device>((last) => props.devices.find((d) => d.id === id) ?? last!);
              return (
                <button
                  type="button"
                  class="ask-option"
                  aria-pressed={id === picked()}
                  disabled={!option().online || busy()}
                  onClick={() => setPicked(id)}
                >
                  <span class="ask-option-label">
                    <Icon name={option().kind} />
                    {option().name}
                  </span>
                  <span class="ask-option-desc">
                    <DevicePoint on={option().online} />
                  </span>
                </button>
              );
            }}
          </For>
        </div>
        <Switch>
          <Match when={picked() !== undefined && check() === undefined && unanswered() === undefined}>
            <p class="move-part-note" role="status">
              Checking {device()?.name}…
            </p>
          </Match>
          <Match when={trouble()}>
            {(why) => (
              <div class="move-trouble">
                <p class="flow-error" role="alert">
                  {why()}
                </p>
                <Button size="sm" disabled={busy() || !device()?.online} onClick={askAgain}>
                  Try again
                </Button>
              </div>
            )}
          </Match>
        </Switch>
      </div>
      <Show when={trouble() === undefined && check()}>
        {(found) => (
          <>
            <Show when={found().running.length > 0}>
              <div class="move-part">
                <p class="move-part-name">Still running in this session</p>
                <ul class="move-running">
                  <For each={runningLines(found().running)}>
                    {(line) => (
                      <li>
                        <ChatIcon name={icons[line.kind]} />
                        <span>{line.text}</span>
                        <Show when={line.end !== ""}>
                          <span class="move-running-end">{line.end}</span>
                        </Show>
                      </li>
                    )}
                  </For>
                </ul>
                <div class="move-options" role="group" aria-label="What to do with it">
                  <Choice value="wait" title="Wait" words={wait()} />
                  <Choice value="stop" title={found().running.length === 1 ? "Stop it" : "Stop them"} words={stop()} />
                </div>
              </div>
            </Show>
            <Show when={found().missing_project}>
              {(missing) => (
                <div class="move-part">
                  <label class="move-part-name" for={folderId}>
                    {props.project} is not on {device()?.name} yet. Where should it go?
                  </label>
                  <input
                    id={folderId}
                    class="dialog-input"
                    value={folderShown()}
                    disabled={busy()}
                    spellcheck={false}
                    onInput={(event) => setFolder(event.currentTarget.value)}
                    onKeyDown={(event) => event.key === "Enter" && void move()}
                  />
                  <p class="move-part-note">{megabytes(missing().bytes)} MB, sent from this PC over your Wi-Fi.</p>
                </div>
              )}
            </Show>
            <Show when={found().shares_folder.length > 0}>
              <div class="move-part">
                <p class="move-part-note">
                  {found()
                    .shares_folder.map((name) => `“${name}”`)
                    .join(" and ")}{" "}
                  {found().shares_folder.length === 1 ? "works" : "work"} in the same folder. The changes there that are not
                  committed go along too.
                </p>
              </div>
            </Show>
          </>
        )}
      </Show>
    </Dialog>
  );
}
