import { Show } from "solid-js";
import { PullMark } from "../drafts/icons";
import type { Landing } from "../protocol/Landing";
import { Button } from "../ui/Button";
import { mergeShare } from "./pace";
import { TideRow } from "./TideRow";

/** A pull request that merges by itself: how many of its checks have ended, and for a moment that it is merged. */
export function MergeRow(props: { landing: Landing; present: () => boolean; stopping: boolean; onCancel(): void }) {
  const far = (): [string, string] | undefined => {
    const { merged, done, total } = props.landing;
    if (merged) return undefined;
    return total === 0 ? ["", "Waiting for the checks to start"] : [`${done} of ${total}`, " checks"];
  };
  return (
    <TideRow
      share={() => mergeShare(props.landing)}
      flows
      present={props.present}
      mark={<PullMark state={props.landing.merged ? "merged" : "open"} />}
      title={props.landing.merged ? `Merged #${props.landing.pull}` : `Merges #${props.landing.pull} when checks pass`}
      far={far()}
      spare={props.landing.total > 0}
    >
      <Show when={!props.landing.merged}>
        <Button kind="ghost" size="sm" disabled={props.stopping} onClick={props.onCancel}>
          Cancel
        </Button>
      </Show>
    </TideRow>
  );
}
