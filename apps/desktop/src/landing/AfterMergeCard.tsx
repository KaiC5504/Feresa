import { Show } from "solid-js";
import { useConnection } from "../client/connection";
import { useMoves } from "../devices/context";
import { PullMark } from "../drafts/icons";
import { ProposalCard, QuietCard } from "../drafts/ProposalCard";
import type { AfterMerge } from "../protocol/AfterMerge";
import type { AfterMergeState } from "../protocol/AfterMergeState";
import type { StepStatus } from "../protocol/StepStatus";
import type { Keep } from "../skills/SkillCard";
import { createAsk } from "../state/ask";
import { Button } from "../ui/Button";
import { afterMergeOf } from "./afterMergeStore";
import "./AfterMergeCard.css";

const KIND = "For after a merge";

const Mark = () => <PullMark state="merged" muted />;

/** Which changes the iPhone app is installed for. */
function whenOf(paths: string[]): string {
  if (paths.length === 0) return "after every merge";
  if (paths.length === 1) return `only when ${paths[0]} changes`;
  return `only when ${paths.slice(0, -1).join(", ")} or ${paths.at(-1)} changes`;
}

/** A command Claude suggests to run after a merge, or to install the iPhone app with. With no id yet it stands for the call that suggests it. */
export function AfterMergeCard(props: { suggestionId?: string; command: string; status: StepStatus; keep: Keep }) {
  const store = afterMergeOf(useConnection());
  const working = () => props.status === "pending" || props.status === "running";
  return (
    <ProposalCard
      mark={<Mark />}
      title={props.command}
      kind={KIND}
      entry={props.suggestionId === undefined ? undefined : store.entry(props.suggestionId)}
      unmade={working() ? "Getting its card ready…" : "This card was not made"}
      gone="This command's card is no longer kept here"
      onRetry={() => store.reload(props.suggestionId!)}
    >
      {(suggestion) => (
        <Show when={suggestion().state === "open"} fallback={<Closed suggestion={suggestion()} />}>
          <Open suggestion={suggestion()} keep={props.keep} />
        </Show>
      )}
    </ProposalCard>
  );
}

const closedWords: Record<Exclude<AfterMergeState, "open">, string> = {
  approved: "Runs after every merge",
  declined: "Declined",
  replaced: "A newer card has the latest command",
};

const closedInstallWords: typeof closedWords = {
  approved: "Installs the iPhone app after a merge",
  declined: "Declined",
  replaced: "A newer card has the latest way to install the app",
};

function Closed(props: { suggestion: AfterMerge }) {
  const words = () => {
    const { state, app_paths, project } = props.suggestion;
    if (state === "open") return "";
    const said = (app_paths === undefined ? closedWords : closedInstallWords)[state];
    return state === "approved" ? `${said} in ${project}` : said;
  };
  return (
    <QuietCard mark={<Mark />} title={props.suggestion.command} off={props.suggestion.state !== "approved"}>
      {words()}
    </QuietCard>
  );
}

function Open(props: { suggestion: AfterMerge; keep: Keep }) {
  const store = afterMergeOf(useConnection());
  const moves = useMoves();
  const { busy, problem, run } = createAsk({
    busy: props.keep("busy", false),
    problem: props.keep<string | undefined>("problem", undefined),
  });
  const live = () => moves.placeOf(props.suggestion.thread_id) === undefined;
  const title = () =>
    `${props.suggestion.app_paths === undefined ? "Run this" : "Install the iPhone app"} after a merge in ${props.suggestion.project}?`;
  /** A new description alone leaves the command as it is. */
  const changes = () => props.suggestion.app_paths !== undefined || props.suggestion.before !== props.suggestion.command;
  const beforeWords = () =>
    props.suggestion.app_paths === undefined
      ? "the command you approved before keeps running"
      : `the app is installed as before, ${whenOf(props.suggestion.app_paths_before ?? [])}`;
  const decide = (approve: boolean) => void run(() => store.decide(props.suggestion.id, approve));
  return (
    <div class="draft-card after-merge" role="group" aria-label={title()}>
      <p class="after-merge-title">{title()}</p>
      <p class="after-merge-why">{props.suggestion.why}</p>
      <Show when={props.suggestion.about}>
        {(about) => <p class="after-merge-why">While it runs, the bar says “{about()}”.</p>}
      </Show>
      <pre>{props.suggestion.command}</pre>
      <Show when={props.suggestion.app_paths}>
        {(paths) => <p class="after-merge-when">Installed {whenOf(paths())}</p>}
      </Show>
      <Show when={changes() && props.suggestion.before}>
        {(before) => (
          <p class="after-merge-before">
            Until you approve, {beforeWords()}: <code>{before()}</code>
          </p>
        )}
      </Show>
      <Show when={live()}>
        <div class="after-merge-acts">
          <Button kind="primary" disabled={busy()} onClick={() => decide(true)}>
            Approve
          </Button>
          <Button disabled={busy()} onClick={() => decide(false)}>
            Decline
          </Button>
        </div>
      </Show>
      <Show when={problem()}>
        {(text) => (
          <p class="after-merge-problem" role="alert">
            {text()}
          </p>
        )}
      </Show>
    </div>
  );
}
