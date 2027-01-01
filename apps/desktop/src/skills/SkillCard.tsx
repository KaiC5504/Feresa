import { type Accessor, createSignal, For, Match, type Setter, Show, Switch } from "solid-js";
import { ChatIcon, type ChatIconName } from "../chat/icons";
import { elapsed } from "../chat/items/ToolStep";
import { useConnection } from "../client/connection";
import { useMoves } from "../devices/context";
import type { SkillPlace } from "../protocol/SkillPlace";
import type { SkillProposal } from "../protocol/SkillProposal";
import type { SkillReview } from "../protocol/SkillReview";
import type { StepStatus } from "../protocol/StepStatus";
import { useSettings } from "../settings/context";
import { messageOf } from "../state/app";
import { useSeconds } from "../state/clock";
import { Button } from "../ui/Button";
import { fallIn } from "../ui/fallIn";
import { countWords, signsOf, verdictWord } from "./findings";
import { SkillFiles, type Spot } from "./SkillFiles";
import { skillsOf } from "./skillsStore";
import "../drafts/drafts.css";
import { ProposalCard, QuietCard } from "../drafts/ProposalCard";
import "./skills.css";

/** Keeps a value of the card under a name while its row comes and goes. */
export type Keep = <T>(key: string, initial: T) => [Accessor<T>, Setter<T>];

const places: { place: SkillPlace; label: string }[] = [
  { place: "all_projects", label: "All projects" },
  { place: "this_project", label: "This project" },
];

/** A skill Claude proposes. With no id yet it stands for the `propose_skill` call. */
export function SkillCard(props: { skillId?: string; name: string; status: StepStatus; keep: Keep }) {
  const skills = skillsOf(useConnection());
  const entry = () => (props.skillId === undefined ? undefined : skills.entry(props.skillId));
  const working = () => props.status === "pending" || props.status === "running";

  return (
    <ProposalCard
      mark={<ChatIcon name="skill" />}
      title={props.name}
      kind="Skill"
      entry={entry()}
      unmade={working() ? "Reading its files…" : "This skill was not proposed"}
      gone="This skill's card is no longer kept here"
      onRetry={() => skills.reload(props.skillId!)}
    >
      {(skill) => (
        <Show when={skill().state === "open"} fallback={<Closed skill={skill()} />}>
          <Open skill={skill()} keep={props.keep} />
        </Show>
      )}
    </ProposalCard>
  );
}

function Closed(props: { skill: SkillProposal }) {
  const words = () => {
    switch (props.skill.state) {
      case "rejected":
        return "Rejected, and its files are deleted";
      case "replaced":
        return "Its files changed. The newer card has them.";
      default:
        return `Approved for ${props.skill.place === "this_project" ? "this project" : "all projects"}. New sessions can use it.`;
    }
  };
  return (
    <QuietCard mark={<ChatIcon name="skill" />} title={props.skill.name} off={props.skill.state !== "approved"}>
      {words()}
    </QuietCard>
  );
}

function Verdict(props: { review: SkillReview }) {
  const now = useSeconds(() => props.review.type === "running");
  const look = (): { icon: ChatIconName; tone: string; words: string; why: string } => {
    const review = props.review;
    if (review.type === "running") {
      const seconds = Math.max(0, Math.floor((now() - review.started_ms) / 1000));
      return {
        icon: "claude",
        tone: "busy",
        words: `Reviewing… ${elapsed(seconds)}`,
        why: "A separate Claude that can only read is going through the files.",
      };
    }
    if (review.type === "failed") return { icon: "info", tone: "none", words: "Not reviewed", why: review.message };
    const icon = ({ good: "check", look_closer: "warn", do_not_approve: "forbid" } as const)[review.verdict];
    return { icon, tone: review.verdict, words: verdictWord[review.verdict], why: review.reason };
  };
  return (
    <div class="skill-verdict">
      <div class={`skill-word ui-row skill-word-${look().tone}`}>
        <span class="skill-mark" onAnimationStart={(event) => void fallIn(event.currentTarget)}>
          <ChatIcon name={look().icon} />
        </span>
        {look().words}
      </div>
      <p>{look().why}</p>
    </div>
  );
}

function Open(props: { skill: SkillProposal; keep: Keep }) {
  const skills = skillsOf(useConnection());
  const moves = useMoves();
  const openSettings = useSettings();
  const [open, setOpen] = props.keep("open", false);
  const [picked, setPicked] = props.keep<Spot | undefined>("spot", undefined);
  const [place, setPlace] = props.keep<SkillPlace>("place", props.skill.installed ?? "all_projects");
  const [own, setOwn] = props.keep("own", props.skill.approval === "name");
  // Not kept with the rest: nothing but this field may hold it.
  const [pin, setPin] = createSignal("");
  const [busy, setBusy] = props.keep<"approve" | "reject" | "review" | undefined>("busy", undefined);
  const [problem, setProblem] = props.keep<string | undefined>("problem", undefined);

  const signs = () => signsOf(props.skill);
  const bad = () => props.skill.review.type === "done" && props.skill.review.verdict === "do_not_approve";
  const update = () => props.skill.installed !== undefined;
  /** Against files the owner approved; any others are no measure for what changed. */
  const compared = () => props.skill.approval !== undefined;
  /** In an update what it changes, and whatever a finding is about. */
  const files = () => {
    const changed = props.skill.files.filter(
      (file) => file.change !== undefined || signs().some((sign) => sign.file === file.path),
    );
    return compared() && changed.length > 0 ? changed : props.skill.files;
  };
  const has = (path: string) => props.skill.files.some((file) => file.path === path);
  const spot = (): Spot => {
    const chosen = picked();
    if (chosen !== undefined && has(chosen.path)) return chosen;
    const first = signs().find((sign) => sign.file !== undefined && has(sign.file));
    return first === undefined ? { path: files()[0]!.path } : { path: first.file!, line: first.line };
  };
  const reviewing = () => props.skill.review.type === "running";
  const live = () => moves.placeOf(props.skill.thread_id) === undefined;
  const lock = (): ReturnType<typeof skills.lock> => (live() ? skills.lock() : {});
  const proof = () => lock().value?.proof;
  /** Why nothing here can be approved, whatever the owner does on the card. */
  const barred = () =>
    lock().value?.here === false ? "This PC has no skill lock, so no skill can be approved here." : lock().problem;
  const ready = () => proof() !== undefined && (proof() === "button" || pin() !== "") && !reviewing() && busy() === undefined;
  let pinField: HTMLInputElement | undefined;

  function act(kind: "approve" | "reject" | "review", call: () => Promise<unknown>) {
    setBusy(kind);
    setProblem();
    call().then(
      () => setBusy(),
      (error: unknown) => {
        setBusy();
        setProblem(messageOf(error));
        // Approve turned itself off and dropped the keyboard.
        if (kind === "approve" && document.activeElement === document.body) pinField?.focus();
      },
    );
  }

  function approve() {
    if (!ready()) return;
    const typed = proof() === "pin" ? { pin: pin() } : {};
    const { id, name, fingerprint } = props.skill;
    act("approve", () =>
      skills.approve({ skill_id: id, name, fingerprint, ...typed, place: place(), own: own() }).finally(() => setPin("")),
    );
  }

  return (
    <div class="draft-card" role="group" aria-label={`Skill: ${props.skill.name}`}>
      <div class="draft-head">
        <ChatIcon name="skill" />
        <span class="draft-title">{props.skill.name}</span>
        <span class="draft-meta">
          <span class="draft-kind">{update() ? "Skill update" : "Skill"}</span>
          <span class="skill-from">{props.skill.source}</span>
          <span>{countWords(props.skill)}</span>
        </span>
      </div>
      <Verdict review={props.skill.review} />
      <Show when={signs().length > 0}>
        <ul class="skill-finds">
          <For each={signs()}>
            {(sign) => (
              <li>
                <ChatIcon name="warn" class={bad() ? "skill-sign-bad" : "skill-sign"} />
                <div>
                  {sign.text}
                  <div class="skill-where">
                    <Show when={sign.file}>
                      {(file) => (
                        <Show when={has(file())} fallback={<span class="skill-at">{file()}</span>}>
                          <button
                            type="button"
                            class="skill-at"
                            onClick={() => {
                              setPicked({ path: file(), line: sign.line });
                              setOpen(true);
                            }}
                          >
                            {sign.line === undefined ? file() : `${file()}:${sign.line}`}
                          </button>
                        </Show>
                      )}
                    </Show>
                    <span>{sign.by}</span>
                  </div>
                </div>
              </li>
            )}
          </For>
        </ul>
      </Show>
      <button type="button" class="skill-fold ui-row" aria-expanded={open()} onClick={() => setOpen((now) => !now)}>
        <ChatIcon name="file" />
        <b>{compared() ? "What changed" : "Files"}</b>
        <span class="skill-names ui-cut ui-grow">
          {files()
            .map((file) => file.path)
            .join(", ")}
        </span>
        <ChatIcon name="chev-d" />
      </button>
      <Show when={open()}>
        <SkillFiles skill={props.skill} files={files()} signs={signs()} bad={bad()} spot={spot()} onPick={setPicked} />
      </Show>
      <Show when={live()}>
        <div class="skill-foot ui-row">
          <div class="skill-places" role="group" aria-label="Where to install it">
            <For each={places}>
              {(one) => (
                <button
                  type="button"
                  aria-pressed={place() === one.place}
                  disabled={busy() === "approve"}
                  onClick={() => setPlace(one.place)}
                >
                  {one.label}
                </button>
              )}
            </For>
          </div>
          <label class="skill-own ui-row">
            <input
              type="checkbox"
              checked={own()}
              disabled={busy() === "approve"}
              onChange={(event) => setOwn(event.currentTarget.checked)}
            />
            My own skill, can be edited freely
          </label>
          <span class="skill-acts ui-row">
            <Show when={props.skill.review.type === "failed"}>
              <Button
                kind="ghost"
                size="sm"
                disabled={busy() !== undefined}
                onClick={() => act("review", () => skills.reviewAgain(props.skill.id))}
              >
                Review again
              </Button>
            </Show>
            <Button
              kind="ghost"
              size="sm"
              disabled={busy() !== undefined}
              onClick={() => act("reject", () => skills.reject(props.skill.id))}
            >
              {busy() === "reject" ? "Rejecting…" : "Reject"}
            </Button>
            <Show when={proof() === "pin"}>
              <input
                ref={pinField}
                type="password"
                class="draft-field skill-pin"
                aria-label={`Your PIN, to approve ${props.skill.name}`}
                placeholder="PIN"
                autocomplete="off"
                value={pin()}
                readOnly={busy() === "approve"}
                onInput={(event) => setPin(event.currentTarget.value)}
                onKeyDown={(event) => event.key === "Enter" && !event.isComposing && approve()}
              />
            </Show>
            <Switch
              fallback={
                <Button kind="primary" size="sm" disabled={!ready()} onClick={approve}>
                  {busy() === "approve" ? "Approving…" : "Approve"}
                </Button>
              }
            >
              <Match when={barred()}>{null}</Match>
              <Match when={lock().value !== undefined && proof() === undefined}>
                <Button kind="primary" size="sm" onClick={() => openSettings("skills")}>
                  Set up approving…
                </Button>
              </Match>
            </Switch>
          </span>
        </div>
      </Show>
      <Show when={problem() ?? barred()}>{(text) => <p class="draft-problem">{text()}</p>}</Show>
    </div>
  );
}
