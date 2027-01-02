import { createEffect, createSignal, on, onCleanup, Show, untrack, useContext } from "solid-js";
import { PresenceContext } from "../chat/news";
import { useConnection } from "../client/connection";
import type { Landing } from "../protocol/Landing";
import type { SessionId } from "../protocol/SessionId";
import type { ThreadId } from "../protocol/ThreadId";
import { createAsk } from "../state/ask";
import { AfterRow } from "./AfterRow";
import { landingsOf } from "./landingsStore";
import { MergeRow } from "./MergeRow";
import type { Tone } from "./tide";
import "./LandingBar.css";

/** The folding's length, as `.landing-fold` in LandingBar.css has it. */
const FOLD_MS = 420;
/** How long what is merged or done stays to be seen. */
const DONE_MS = 2600;
/** What failed stays longer, and for a while when nothing follows it. */
const FAILED_MS = 6000;
const FAILED_LAST_MS = 60_000;

/** Says over the message box that the session's pull request merges by itself, until it has or will not, and then the command that follows. */
export function LandingBar(props: { session: SessionId | undefined; thread: ThreadId }) {
  const landings = landingsOf(useConnection());
  const isPresent = useContext(PresenceContext);
  const now = () => (props.session === undefined ? undefined : landings.of(props.session));
  // The last one stays while the bar folds away.
  const [shown, setShown] = createSignal<Landing | undefined>(untrack(now));
  const [gone, setGone] = createSignal(false);
  const [rises, setRises] = createSignal(false);
  let shownAt = 0;
  const stays = (landing: Landing, followed: boolean) => {
    if (landing.failed !== undefined) return followed ? FAILED_MS : FAILED_LAST_MS;
    return landing.merged || landing.run?.done ? DONE_MS : 0;
  };
  /** A failure that came while what was before it still had to be seen: what follows comes at once. */
  let missed: Landing | undefined;
  createEffect(
    on(
      now,
      (landing) => {
        let timer: ReturnType<typeof setTimeout> | undefined;
        onCleanup(() => clearTimeout(timer));
        const show = (next: Landing | undefined) => {
          if (next === undefined) {
            setGone(true);
            timer = setTimeout(() => setShown(undefined), FOLD_MS);
            return;
          }
          if (untrack(shown) === undefined) setRises(true);
          shownAt = Date.now();
          setGone(false);
          setShown(next);
        };
        const step = () => {
          const next = missed ?? landing;
          const before = untrack(shown);
          const left =
            before !== undefined && before.session_id === props.session
              ? shownAt + stays(before, next !== undefined) - Date.now()
              : 0;
          if (left > 0) {
            timer = setTimeout(step, left);
            return;
          }
          missed = undefined;
          show(next);
          if (next !== landing) step();
        };
        if (missed?.session_id !== props.session) missed = undefined;
        if (landing?.failed !== undefined) missed = landing;
        step();
      },
      { defer: true },
    ),
  );
  return (
    <Show when={shown() !== undefined}>
      <div
        class="landing-fold"
        classList={{ "landing-rises": rises(), "landing-gone": gone() }}
        inert={gone()}
      >
        <div>
          <Bar landing={shown()!} present={() => isPresent(props.thread)} onEnd={(landing) => (landing.after === undefined ? landings.cancel : landings.stop)(landing.session_id)} />
        </div>
      </div>
    </Show>
  );
}

function Bar(props: { landing: Landing; present: () => boolean; onEnd(landing: Landing): Promise<unknown> }) {
  const { busy, problem, run } = createAsk();
  const end = () => void run(() => props.onEnd(props.landing));
  const tone = (): Tone => {
    const { failed, trouble, after, checks, run } = props.landing;
    if (failed !== undefined) return "failed";
    const waits = trouble !== undefined || after === "away";
    return waits || (!run?.done && run?.stage?.again) || checks?.some((check) => check.again) ? "again" : "plain";
  };
  return (
    <section
      class="landing"
      data-tone={tone()}
      aria-label={props.landing.after === undefined ? "Merges by itself" : "After the merge"}
    >
      <Show when={props.landing.after === undefined} fallback={<AfterRow landing={props.landing} tone={tone()} present={props.present} stopping={busy()} onStop={end} />}>
        <MergeRow landing={props.landing} tone={tone()} present={props.present} stopping={busy()} onCancel={end} />
      </Show>
      <Show when={props.landing.trouble ?? props.landing.needs}>
        {(needs) => (
          <p class="landing-needs" role="status">
            {needs()}
          </p>
        )}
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
