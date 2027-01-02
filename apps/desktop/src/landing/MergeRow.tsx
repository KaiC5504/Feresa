import { createSignal, createUniqueId, For, Show } from "solid-js";
import { PullMark } from "../drafts/icons";
import type { Landing } from "../protocol/Landing";
import type { LandingCheck } from "../protocol/LandingCheck";
import { Button } from "../ui/Button";
import { mergeShare } from "./pace";
import type { Tone } from "./tide";
import { TideRow } from "./TideRow";

type Props = { landing: Landing; tone: Tone; present: () => boolean; stopping: boolean; onCancel(): void };

/** A pull request that merges by itself: how many of its checks have ended, and for a moment how that went. A click opens the checks. */
export function MergeRow(props: Props) {
  const id = createUniqueId();
  const [open, setOpen] = createSignal(false);
  const checks = () => props.landing.checks ?? [];
  const ended = () => props.landing.merged || props.landing.failed !== undefined;
  const title = () => {
    const { merged, failed, pull } = props.landing;
    if (merged) return `Merged #${pull}`;
    const again = checks().find((check) => check.again);
    return failed ?? (again ? `Second try: ${again.name}` : `Merges #${pull} when checks pass`);
  };
  const far = (): [string, string] | undefined => {
    const { merged, failed, trouble, done, total } = props.landing;
    if (merged) return undefined;
    if (failed !== undefined) return ["", "Claude fixes it"];
    if (trouble !== undefined) return ["", "Waiting"];
    return total === 0 ? ["", "Waiting for the checks to start"] : [`${done} of ${total}`, ""];
  };
  return (
    <>
      <TideRow
        share={() => mergeShare(props.landing)}
        flows
        tone={props.tone}
        present={props.present}
        mark={<PullMark state={props.landing.merged ? "merged" : "open"} checks={props.landing.failed === undefined ? undefined : "failure"} />}
        title={title()}
        far={far()}
        spare={props.landing.total === 0}
        details={checks().length > 0 ? { label: "The checks", id, open: open(), toggle: () => setOpen(!open()) } : undefined}
      >
        <Show when={!ended()}>
          <Button kind="ghost" size="sm" disabled={props.stopping} onClick={props.onCancel}>
            Cancel
          </Button>
        </Show>
      </TideRow>
      <Show when={checks().length > 0}>
        <div class="landing-more" classList={{ "landing-opened": open() }} id={id} inert={!open()}>
          <div>
            <Checks checks={checks()} />
          </div>
        </div>
      </Show>
    </>
  );
}

const words = { failure: "Failed", pending: "Running", success: "Passed", neutral: "Skipped" };
const order = Object.keys(words);

function Checks(props: { checks: LandingCheck[] }) {
  const sorted = () =>
    props.checks.toSorted((a, b) => order.indexOf(a.state) - order.indexOf(b.state) || Number(b.again ?? 0) - Number(a.again ?? 0));
  return (
    <ul class="landing-checks">
      <For each={sorted()}>
        {(check) => (
          <li data-state={check.again ? "again" : check.state}>
            {check.name}
            <span>{check.again ? "Second try" : words[check.state]}</span>
          </li>
        )}
      </For>
    </ul>
  );
}
