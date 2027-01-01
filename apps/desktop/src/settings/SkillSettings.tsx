import { createSignal, createUniqueId, For, Match, Show, Switch } from "solid-js";
import { useConnection } from "../client/connection";
import type { SkillLockState } from "../protocol/SkillLockState";
import type { SkillProof } from "../protocol/SkillProof";
import { skillsOf } from "../skills/skillsStore";
import { createAsk } from "../state/ask";
import { Alert } from "../ui/Alert";
import { Button } from "../ui/Button";
import type { CategoryProps } from "./Settings";
import "./SkillSettings.css";

const WAYS: { proof: SkillProof; name: string; about: string }[] = [
  { proof: "pin", name: "With a PIN", about: "You type it on the card, so no Claude can approve a skill by itself." },
  {
    proof: "button",
    name: "Just the button",
    about: "Quickest, but a Claude or any program running as you could approve a skill too.",
  },
];

/** How the owner shows that it is them who approves a skill, as this device's skill lock has it. */
export function SkillSettings(props: CategoryProps) {
  const skills = skillsOf(useConnection());
  const titleId = createUniqueId();
  return (
    <div class="approving">
      <div class="approving-set">
        <h4 id={titleId}>How you approve a skill</h4>
        <Switch>
          <Match when={skills.lock().value?.here === false}>
            <p class="approving-help">This PC has no skill lock, so Claude proposes no skills here.</p>
          </Match>
          <Match when={skills.lock().value}>{(lock) => <Ways {...props} lock={lock()} labelledBy={titleId} />}</Match>
          <Match when={skills.lock().problem}>
            {(problem) => (
              <>
                <Alert class="flow-error" text={problem()} />
                <div class="approving-acts ui-row">
                  <Button size="sm" onClick={() => void skills.readLock()}>
                    Try again
                  </Button>
                </div>
              </>
            )}
          </Match>
        </Switch>
      </div>
    </div>
  );
}

/** What the fields below the ways are for; `set_up` is the one that Windows asks about. */
type Step = "set_up" | "change" | "to_pin" | "to_button";

const noPins = { current: "", fresh: "", again: "" };

function Ways(props: CategoryProps & { lock: SkillLockState; labelledBy: string }) {
  const skills = skillsOf(useConnection());
  const [picked, setPicked] = createSignal<SkillProof>(props.lock.proof ?? "pin");
  const [asked, setAsked] = createSignal<"change" | "reset">();
  // Only here, and only until the lock has answered.
  const [pins, setPins] = createSignal(noPins);
  const [problem, setProblem] = createSignal<string>();
  const [saved, setSaved] = createSignal(false);
  const { busy, run } = createAsk({ busy: props.busy, problem: [problem, setProblem] });
  const group = createUniqueId();
  let root!: HTMLDivElement;

  const step = (): Step | undefined => {
    const { proof } = props.lock;
    if (proof === undefined || asked() === "reset") return "set_up";
    if (picked() !== proof) return picked() === "pin" ? "to_pin" : "to_button";
    return asked() === "change" ? "change" : undefined;
  };
  const needsCurrent = () => step() === "change" || step() === "to_button";
  const needsNew = () => step() !== undefined && picked() === "pin";
  const isComplete = () =>
    (!needsCurrent() || pins().current !== "") && (!needsNew() || (pins().fresh !== "" && pins().again !== ""));
  const action = () => {
    switch (step()) {
      case "set_up":
        return asked() === "reset" ? "Set up again" : "Set up";
      case "change":
        return "Change PIN";
      case "to_pin":
        return "Use this PIN";
      default:
        return "Use just the button";
    }
  };

  /** The button or field the keyboard was on may have gone. */
  const refocus = () =>
    queueMicrotask(() =>
      (root.querySelector<HTMLElement>('input[type="password"]') ?? root.querySelector<HTMLElement>(":checked"))?.focus(),
    );
  function turnTo(proof: SkillProof, ask: "change" | "reset" | undefined) {
    setPicked(proof);
    setAsked(ask);
    setPins(noPins);
    setProblem();
    setSaved(false);
  }

  async function save() {
    if (busy() || !isComplete()) return;
    const { current, fresh, again } = pins();
    if (needsNew() && fresh !== again) {
      setPins({ current, fresh, again: "" });
      setProblem("The two new PINs are not the same.");
      root.querySelector<HTMLElement>("[data-again]")?.focus();
      return;
    }
    const windowsAsks = step() === "set_up";
    const change = {
      proof: picked(),
      ...(needsNew() ? { pin: fresh } : {}),
      ...(needsCurrent() ? { current_pin: current } : {}),
      reset: asked() === "reset",
    };
    await run(async () => {
      try {
        await skills.setLock(change);
        turnTo(change.proof, undefined);
        setSaved(true);
      } finally {
        setPins(noPins);
        if (windowsAsks) await props.toFront();
      }
    });
    refocus();
  }

  const field = (label: string, which: keyof typeof noPins, help?: string) => {
    const id = createUniqueId();
    return (
      <div class="approving-field">
        <label for={id}>{label}</label>
        <input
          id={id}
          type="password"
          class="dialog-input"
          autocomplete="off"
          aria-describedby={help === undefined ? undefined : `${id}-help`}
          data-again={which === "again" ? "" : undefined}
          disabled={busy()}
          value={pins()[which]}
          onInput={(event) => setPins({ ...pins(), [which]: event.currentTarget.value })}
          onKeyDown={(event) => {
            if (event.key !== "Enter" || event.isComposing) return;
            event.preventDefault();
            void save();
          }}
        />
        <Show when={help}>
          <p id={`${id}-help`} class="approving-help">
            {help}
          </p>
        </Show>
      </div>
    );
  };

  return (
    <div ref={root}>
      <div class="approving-ways" role="radiogroup" aria-labelledby={props.labelledBy}>
        <For each={WAYS}>
          {(way) => (
            <label class="approving-way">
              <input
                type="radio"
                class="sr-only"
                name={group}
                aria-label={way.name}
                aria-describedby={`${group}-${way.proof}`}
                checked={picked() === way.proof}
                disabled={busy()}
                onChange={() => turnTo(way.proof, asked() === "reset" ? "reset" : undefined)}
              />
              <span class="approving-dot" aria-hidden="true" />
              <span>
                <b>{way.name}</b>
                <span id={`${group}-${way.proof}`}>{way.about}</span>
              </span>
            </label>
          )}
        </For>
      </div>
      <Show when={needsCurrent()}>{field("Current PIN", "current")}</Show>
      <Show when={needsNew()}>
        {field("New PIN", "fresh", "6 to 64 characters of any kind.")}
        {field("Repeat the new PIN", "again")}
      </Show>
      <Alert class="flow-error" text={problem()} />
      <p class="approving-help" role="status">
        <Switch>
          <Match when={step() === "set_up"}>
            {busy() ? "Windows asks for your permission now." : "Windows asks for your permission this one time."}
          </Match>
          <Match when={saved()}>
            {props.lock.proof === "pin" ? "Saved. Each skill's card asks for this PIN now." : "Saved. The button alone approves a skill now."}
          </Match>
        </Switch>
      </p>
      <div class="approving-acts ui-row">
        <Show
          when={step()}
          fallback={
            <Show when={props.lock.proof === "pin"}>
              <Button onClick={() => (turnTo("pin", "change"), refocus())}>Change PIN</Button>
            </Show>
          }
        >
          <Button kind="primary" disabled={busy() || !isComplete()} onClick={() => void save()}>
            {action()}
          </Button>
          <Show when={props.lock.proof}>
            {(proof) => (
              <Button disabled={busy()} onClick={() => (turnTo(proof(), undefined), refocus())}>
                Cancel
              </Button>
            )}
          </Show>
        </Show>
        <Show when={props.lock.proof === "pin" && asked() !== "reset"}>
          <Button kind="ghost" disabled={busy()} onClick={() => (turnTo(picked(), "reset"), refocus())}>
            Forgot it?
          </Button>
        </Show>
      </div>
    </div>
  );
}
