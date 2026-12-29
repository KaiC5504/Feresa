import { createMemo, For, Match, Switch } from "solid-js";
import { openLink } from "../chat/links";
import type { GithubCheck } from "../protocol/GithubCheck";
import { useSeconds } from "../state/clock";
import { duration } from "./format";
import { GhIcon } from "./icons";

/** "2 passed, 1 running": what the checks card's head says. */
export function checksLine(checks: GithubCheck[]): string {
  const count = (state: GithubCheck["state"]) => checks.filter((c) => c.state === state).length;
  const parts = [
    [count("success"), "passed"],
    [count("failure"), "failed"],
    [count("pending"), "running"],
    [count("neutral"), "skipped"],
  ] as const;
  return parts
    .filter(([n]) => n > 0)
    .map(([n, word]) => `${n} ${word}`)
    .join(", ");
}

function CheckRow(props: { check: GithubCheck; now: number }) {
  const time = () => {
    const { started_ms, completed_ms } = props.check;
    if (started_ms === undefined) return "";
    if (completed_ms === undefined) return props.check.state === "pending" ? `running ${duration(props.now - started_ms)}` : "";
    return duration(completed_ms - started_ms);
  };
  return (
    <div class="gh-check">
      <Switch>
        <Match when={props.check.state === "success"}>
          <GhIcon name="check" class="gh-pass" />
        </Match>
        <Match when={props.check.state === "failure"}>
          <GhIcon name="cross" class="gh-fail" />
        </Match>
        <Match when={props.check.state === "pending"}>
          <span class="gh-dot" role="img" aria-label="Running" />
        </Match>
        <Match when={props.check.state === "neutral"}>
          <GhIcon name="issueSkipped" class="gh-neutral" />
        </Match>
      </Switch>
      <span>{props.check.name}</span>
      <span class="gh-check-time">{time()}</span>
      <button
        type="button"
        class="gh-details ui-inline"
        disabled={props.check.url === undefined}
        onClick={() => openLink(props.check.url ?? null)}
      >
        Details <GhIcon name="ext" />
      </button>
    </div>
  );
}

/** Every check with its state and time; Details opens its log on GitHub. */
export function Checks(props: { checks: GithubCheck[] }) {
  const counting = createMemo(() => props.checks.some((c) => c.state === "pending" && c.started_ms !== undefined));
  const now = useSeconds(counting);
  return <For each={props.checks}>{(check) => <CheckRow check={check} now={now()} />}</For>;
}
