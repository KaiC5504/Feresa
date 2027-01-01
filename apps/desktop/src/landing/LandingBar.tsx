import { createEffect, createSignal, on, onCleanup, Show, untrack } from "solid-js";
import { useConnection } from "../client/connection";
import { PullMark } from "../drafts/icons";
import type { Landing } from "../protocol/Landing";
import type { SessionId } from "../protocol/SessionId";
import { createAsk } from "../state/ask";
import { Button } from "../ui/Button";
import { landingsOf } from "./landingsStore";
import "./LandingBar.css";

/** The folding's length, as `.landing-fold` in LandingBar.css has it. */
const FOLD_MS = 420;

/** Says over the message box that the session's pull request merges by itself, until it has or will not. */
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
          <Bar landing={shown()!} onCancel={(session) => landings.cancel(session)} />
        </div>
      </div>
    </Show>
  );
}

function Bar(props: { landing: Landing; onCancel(session: SessionId): Promise<unknown> }) {
  const { busy, problem, run } = createAsk();
  return (
    <section class="landing" aria-label="Merges by itself">
      <div class="landing-row">
        <PullMark state="merged" />
        <strong>Merges #{props.landing.pull} when checks pass</strong>
        <Show when={props.landing.total > 0} fallback={<span class="landing-count">Waiting for the checks to start</span>}>
          <span class="landing-track">
            <i style={{ transform: `scaleX(${Math.min(1, props.landing.done / props.landing.total)})` }} />
          </span>
          <span class="landing-count">
            {props.landing.done} of {props.landing.total}
          </span>
        </Show>
        <Button kind="ghost" size="sm" disabled={busy()} onClick={() => void run(() => props.onCancel(props.landing.session_id))}>
          Cancel
        </Button>
      </div>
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
