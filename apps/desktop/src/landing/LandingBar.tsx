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
import "./LandingBar.css";

/** The folding's length, as `.landing-fold` in LandingBar.css has it. */
const FOLD_MS = 420;
/** How long what is merged or done stays to be seen. */
const DONE_MS = 2600;

/** Says over the message box that the session's pull request merges by itself, until it has or will not, and then the command that follows. */
export function LandingBar(props: { session: SessionId | undefined; thread: ThreadId }) {
  const landings = landingsOf(useConnection());
  const isPresent = useContext(PresenceContext);
  const now = () => (props.session === undefined ? undefined : landings.of(props.session));
  // The last one stays while the bar folds away.
  const [shown, setShown] = createSignal<Landing | undefined>(untrack(now));
  const [gone, setGone] = createSignal(false);
  const [rises, setRises] = createSignal(false);
  let doneAt: number | undefined;
  createEffect(
    on(
      now,
      (landing) => {
        let timer: ReturnType<typeof setTimeout> | undefined;
        onCleanup(() => clearTimeout(timer));
        const show = () => {
          if (landing !== undefined) {
            if (shown() === undefined) setRises(true);
            doneAt = landing.merged || landing.run?.done ? Date.now() : undefined;
            setGone(false);
            setShown(landing);
            return;
          }
          setGone(true);
          timer = setTimeout(() => setShown(undefined), FOLD_MS);
        };
        const before = untrack(shown);
        const stays = doneAt !== undefined && before?.session_id === props.session ? doneAt + DONE_MS - Date.now() : 0;
        if (stays > 0) timer = setTimeout(show, stays);
        else show();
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
  return (
    <section
      class="landing"
      aria-label={props.landing.after === undefined ? "Merges by itself" : "After the merge"}
    >
      <Show when={props.landing.after === undefined} fallback={<AfterRow landing={props.landing} present={props.present} stopping={busy()} onStop={end} />}>
        <MergeRow landing={props.landing} present={props.present} stopping={busy()} onCancel={end} />
      </Show>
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
