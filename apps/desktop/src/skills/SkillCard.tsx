import { createEffect, createSignal, For, type JSX, Match, onCleanup, type Setter, type Accessor, Show, Switch } from "solid-js";
import { ChatIcon, type ChatIconName } from "../chat/icons";
import { elapsed } from "../chat/items/ToolStep";
import { useConnection } from "../client/connection";
import { useMoves } from "../devices/context";
import type { SkillPlace } from "../protocol/SkillPlace";
import type { SkillProposal } from "../protocol/SkillProposal";
import type { SkillReview } from "../protocol/SkillReview";
import type { StepStatus } from "../protocol/StepStatus";
import { messageOf } from "../state/app";
import { Button } from "../ui/Button";
import { countWords, signsOf, verdictWord } from "./findings";
import { SkillFiles, type Spot } from "./SkillFiles";
import { skillsOf } from "./skillsStore";
import "../drafts/drafts.css";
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
  const ready = () => {
    const now = entry();
    return now?.state === "ready" ? now.skill : undefined;
  };
  const failed = () => {
    const now = entry();
    return now?.state === "failed" ? now.message : undefined;
  };
  const working = () => props.status === "pending" || props.status === "running";

  return (
    <Switch>
      <Match when={ready()?.state === "open"}>
        <Open skill={ready()!} keep={props.keep} />
      </Match>
      <Match when={ready()}>{(skill) => <Closed skill={skill()} />}</Match>
      <Match when={props.skillId === undefined}>
        <Quiet name={props.name}>{working() ? "Reading its files…" : "This skill was not proposed"}</Quiet>
      </Match>
      <Match when={entry()?.state === "gone"}>
        <Quiet name={props.name}>This skill's card is no longer kept here</Quiet>
      </Match>
      <Match when={failed()}>
        {(message) => (
          <Quiet
            name={props.name}
            end={
              <Button size="sm" onClick={() => skills.reload(props.skillId!)}>
                Retry
              </Button>
            }
          >
            {message()}
          </Quiet>
        )}
      </Match>
      <Match when={true}>
        <Quiet name={props.name}>
          <span class="draft-kind">Skill</span>
        </Quiet>
      </Match>
    </Switch>
  );
}

function Quiet(props: { name: string; off?: boolean; end?: JSX.Element; children: JSX.Element }) {
  return (
    <div class="draft-card" classList={{ "draft-discarded": props.off }}>
      <div class="draft-head">
        <ChatIcon name="skill" />
        <span class="draft-title">{props.name}</span>
        <Show when={props.end}>
          <span class="draft-acts">{props.end}</span>
        </Show>
        <span class="draft-meta">{props.children}</span>
      </div>
    </div>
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
    <Quiet name={props.skill.name} off={props.skill.state !== "approved"}>
      {words()}
    </Quiet>
  );
}

function Verdict(props: { review: SkillReview }) {
  const [now, setNow] = createSignal(Date.now());
  createEffect(() => {
    if (props.review.type !== "running") return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 1000);
    onCleanup(() => clearInterval(timer));
  });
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
      <div class={`skill-word skill-word-${look().tone}`}>
        <ChatIcon name={look().icon} />
        {look().words}
      </div>
      <p>{look().why}</p>
    </div>
  );
}

function Open(props: { skill: SkillProposal; keep: Keep }) {
  const skills = skillsOf(useConnection());
  const moves = useMoves();
  const [open, setOpen] = props.keep("open", false);
  const [picked, setPicked] = props.keep<Spot | undefined>("spot", undefined);
  const [place, setPlace] = props.keep<SkillPlace>("place", props.skill.installed ?? "all_projects");
  const [own, setOwn] = props.keep("own", props.skill.approval === "name");
  const [typed, setTyped] = props.keep("typed", "");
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
  const ready = () => typed() === props.skill.name && !reviewing() && busy() === undefined;

  function act(kind: "approve" | "reject" | "review", call: () => Promise<void>) {
    setBusy(kind);
    setProblem();
    call().then(
      () => setBusy(),
      (error: unknown) => {
        setBusy();
        setProblem(messageOf(error));
      },
    );
  }

  function approve() {
    if (!ready()) return;
    act("approve", () =>
      skills.approve({ skill_id: props.skill.id, typed_name: typed(), place: place(), own: own() }),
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
      <button type="button" class="skill-fold" aria-expanded={open()} onClick={() => setOpen((now) => !now)}>
        <ChatIcon name="file" />
        <b>{compared() ? "What changed" : "Files"}</b>
        <span class="skill-names">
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
        <div class="skill-foot">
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
          <label class="skill-own">
            <input
              type="checkbox"
              checked={own()}
              disabled={busy() === "approve"}
              onChange={(event) => setOwn(event.currentTarget.checked)}
            />
            My own skill, can be edited freely
          </label>
          <span class="skill-acts">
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
            <input
              class="draft-field skill-name"
              aria-label={`Type ${props.skill.name} to approve it`}
              placeholder={`Type ${props.skill.name}`}
              autocomplete="off"
              spellcheck={false}
              value={typed()}
              disabled={busy() === "approve"}
              onInput={(event) => setTyped(event.currentTarget.value)}
              onKeyDown={(event) => event.key === "Enter" && !event.isComposing && approve()}
            />
            <Button kind="primary" size="sm" disabled={!ready()} onClick={approve}>
              {busy() === "approve" ? "Approving…" : "Approve"}
            </Button>
          </span>
        </div>
        <Show when={busy() === "approve"}>
          <p class="skill-prompt">Windows asks for your permission now.</p>
        </Show>
      </Show>
      <Show when={problem()}>{(text) => <p class="draft-problem">{text()}</p>}</Show>
    </div>
  );
}
