import { createEffect, createSignal, on, onCleanup, Show, untrack } from "solid-js";
import { useConnection } from "../client/connection";
import { PullMark } from "../drafts/icons";
import type { AfterMergeStep } from "../protocol/AfterMergeStep";
import type { Landing } from "../protocol/Landing";
import type { SessionId } from "../protocol/SessionId";
import { createAsk } from "../state/ask";
import { Button } from "../ui/Button";
import { landingsOf } from "./landingsStore";
import "./LandingBar.css";

/** The folding's length, as `.landing-fold` in LandingBar.css has it. */
const FOLD_MS = 420;

/** Says over the message box that the session's pull request merges by itself, until it has or will not, and then the command that follows. */
export function LandingBar(props: { session: SessionId | undefined }) {
  const landings = landingsOf(useConnection());
  const now = () => (props.session === undefined ? undefined : landings.of(props.session));
  // The last one stays while the bar folds away.
  const [shown, setShown] = createSignal<Landing | undefined>(untrack(now));
  const [rises, setRises] = createSignal(false);
  createEffect(
    on(
      now,
      (landing) => {
        if (landing !== undefined) {
          if (shown() === undefined) setRises(true);
          setShown(landing);
          return;
        }
        const timer = setTimeout(() => setShown(undefined), FOLD_MS);
        onCleanup(() => clearTimeout(timer));
      },
      { defer: true },
    ),
  );
  return (
    <Show when={shown() !== undefined}>
      <div
        class="landing-fold"
        classList={{ "landing-rises": rises(), "landing-gone": now() === undefined }}
        inert={now() === undefined}
      >
        <div>
          <Bar landing={shown()!} onEnd={(landing) => (landing.after === undefined ? landings.cancel : landings.stop)(landing.session_id)} />
        </div>
      </div>
    </Show>
  );
}

function titleOf({ pull, after }: Landing): string {
  if (after === undefined) return `Merges #${pull} when checks pass`;
  return pull === undefined ? "Merged" : `#${pull} is merged`;
}

const stepWords: Record<AfterMergeStep, string> = {
  due: "The command that follows runs soon",
  runs: "Running the command that follows",
  installs: "Installing the iPhone app",
  away: "The app waits for the iPhone",
};

const beforeCount = ({ after }: Landing) => (after === undefined ? "Waiting for the checks to start" : stepWords[after]);

function Bar(props: { landing: Landing; onEnd(landing: Landing): Promise<unknown> }) {
  const { busy, problem, run } = createAsk();
  return (
    <section class="landing" aria-label={props.landing.after === undefined ? "Merges by itself" : "After the merge"}>
      <div class="landing-row">
        <PullMark state="merged" />
        <strong>{titleOf(props.landing)}</strong>
        <Show when={props.landing.total > 0} fallback={<span class="landing-count">{beforeCount(props.landing)}</span>}>
          <span class="landing-track">
            <i style={{ transform: `scaleX(${Math.min(1, props.landing.done / props.landing.total)})` }} />
          </span>
          <span class="landing-count">
            {props.landing.done} of {props.landing.total}
          </span>
        </Show>
        <Show when={props.landing.after !== "due"}>
          <Button kind="ghost" size="sm" disabled={busy()} onClick={() => void run(() => props.onEnd(props.landing))}>
            {props.landing.after === undefined ? "Cancel" : "Stop"}
          </Button>
        </Show>
      </div>
      <Show when={props.landing.trouble}>
        {(why) => (
          <p class="landing-trouble" role="status">
            Can’t merge yet: {why()}
          </p>
        )}
      </Show>
      <Show when={props.landing.after === "away"}>
        <div class="landing-away" role="status">
          <Show when={props.landing.needs}>{(needs) => <p class="landing-needs">{needs()}</p>}</Show>
          <p>Feresa tries again by itself.</p>
        </div>
      </Show>
      <Show when={problem()}>
        {(text) => (
          <p class="landing-problem" role="alert">
            {text()}
          </p>
        )}
      </Show>
    </section>
  );
}
