import { createComputed, createEffect, createMemo, createSignal, on, onCleanup, Show } from "solid-js";
import type { PhoneCode } from "../protocol/PhoneCode";
import { prefersReducedMotion } from "../shell/panelMotion";
import { Button } from "../ui/Button";
import { createPixelRatio } from "../ui/pixelRatio";
import { Skeleton } from "../ui/Skeleton";
import type { PhoneStore } from "./store";

/** How long the code takes to give way to the joined stars; `--join-ms` in the CSS. */
const JOIN_MS = 420;
/** `--phone-stage` in the CSS: the white square the code sits in. */
const STAGE = 268;
/** Modules of white a camera needs around a code. */
const QUIET = 4;

/** The code to scan, which gives way to the PC's and the phone's star joined by a line. */
export function AddPhone(props: { store: PhoneStore }) {
  const store = props.store;
  const [leaving, setLeaving] = createSignal<PhoneCode>();
  const phones = () => store.status()?.phones ?? [];
  const asking = () => store.pairing() || store.status() === undefined;

  let foot!: HTMLDivElement;
  let another: HTMLButtonElement | undefined;
  let cancel: HTMLButtonElement | undefined;
  let last: PhoneCode | undefined;
  let hadFocus = false;
  // Runs before the page changes, while the button that is about to go still has the keyboard.
  createComputed(
    on(
      () => store.joined()?.id,
      (id) => id !== undefined && (hadFocus = foot?.contains(document.activeElement) ?? false),
    ),
  );
  createEffect(() => (last = store.code() ?? last));
  createEffect(
    on(
      () => store.joined()?.id,
      (id) => {
        if (id === undefined) return void setLeaving();
        if (hadFocus) another?.focus();
        if (last === undefined || prefersReducedMotion()) return;
        setLeaving(last);
        const timer = setTimeout(() => setLeaving(), JOIN_MS);
        onCleanup(() => clearTimeout(timer));
      },
    ),
  );

  const words = createMemo((): { title: string; text?: string } => {
    if (store.away() && asking()) return { title: "Feresa's core is away", text: "A code shows here once it is back." };
    if (store.problem() !== undefined) return { title: "Your phones could not be read" };
    if (asking()) return { title: phones().length > 0 ? "Add another iPhone" : "Add your iPhone", text: "Open Feresa on it and scan this." };
    if (store.joined() !== undefined && !store.away()) return { title: "Connected", text: "Your phone and PC now know each other." };
    if (phones().length > 1) return { title: "Paired", text: "Your phones and PC know each other." };
    return { title: "Paired", text: "Your phone and PC know each other." };
  });
  const failed = () => (store.away() ? undefined : (store.problem() ?? store.codeProblem()));
  const shownCode = () => (store.pairing() && !store.away() ? store.code() : leaving());
  const waiting = () => asking() && !store.away() && failed() === undefined && store.code() === undefined;
  const farName = () => store.joined()?.name ?? (phones().length > 1 ? `${phones().length} iPhones` : (phones()[0]?.name ?? "iPhone"));

  return (
    <section class="card phone-add" aria-labelledby="phone-add-title">
      <h2 id="phone-add-title">{words().title}</h2>
      <p class="phone-words">{words().text}</p>
      <div class="phone-stage" aria-busy={waiting()}>
        <Show when={shownCode()}>{(code) => <CodeToScan code={code()} leaving={store.code() === undefined} />}</Show>
        <Show when={waiting()}>
          <Skeleton width="100%" height="100%" radius="var(--r-card)" />
        </Show>
        <Show when={failed()}>
          {(message) => (
            <p class="flow-error phone-failed" role="alert">
              {message()}
            </p>
          )}
        </Show>
        <Show when={!asking() || store.away()}>
          <Stars far={farName()} joined={!asking()} joining={leaving() !== undefined} />
        </Show>
      </div>
      <div ref={foot} class="phone-foot">
        <Show when={store.pairing() && !store.away() && store.code() !== undefined}>
          <p class="phone-countdown">Works once, for the next {clock(store.secondsLeft())}</p>
        </Show>
        <Show when={failed()}>
          <Button onClick={store.retry}>Try again</Button>
        </Show>
        <Show when={phones().length > 0 && store.problem() === undefined}>
          <Show
            when={asking()}
            fallback={
              <Button
                ref={another}
                disabled={store.away()}
                onClick={() => {
                  store.addAnother();
                  cancel?.focus();
                }}
              >
                Add another
              </Button>
            }
          >
            <Button
              ref={cancel}
              kind="ghost"
              onClick={() => {
                store.cancelAdding();
                another?.focus();
              }}
            >
              Cancel
            </Button>
          </Show>
        </Show>
      </div>
      <div class="phone-said" aria-live="polite">
        <Show when={store.joined()}>{(phone) => `Connected. ${phone().name} is paired with this PC.`}</Show>
      </div>
    </section>
  );
}

const clock = (seconds: number) => `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;

/** Every dark run of modules as one path, so no seam shows between two of them. */
function modulesPath(code: PhoneCode): string {
  let path = "";
  for (let y = 0; y < code.size; y++) {
    const row = code.modules.slice(y * code.size, (y + 1) * code.size);
    for (const run of row.matchAll(/1+/g)) path += `M${run.index} ${y}h${run[0].length}v1h-${run[0].length}z`;
  }
  return path;
}

function CodeToScan(props: { code: PhoneCode; leaving: boolean }) {
  const ratio = createPixelRatio();
  const across = () => props.code.size + 2 * QUIET;
  // Every module as many whole device pixels as fit, or some would be drawn wider than others.
  const width = () => (Math.max(1, Math.floor((STAGE * ratio()) / across())) * across()) / ratio();
  const path = createMemo(() => modulesPath(props.code));
  return (
    <div class="phone-code" data-leaving={props.leaving ? "" : undefined} aria-hidden={props.leaving ? "true" : undefined}>
      <svg
        role="img"
        aria-label="Code for your iPhone to scan"
        width={width()}
        height={width()}
        viewBox={`${-QUIET} ${-QUIET} ${across()} ${across()}`}
        shape-rendering="crispEdges"
      >
        <path d={path()} fill="var(--code-dark)" />
      </svg>
    </div>
  );
}

/** This PC's star and the phone's, with the line between them once they are paired. */
function Stars(props: { far: string; joined: boolean; joining: boolean }) {
  return (
    <div class="phone-stars" data-joined={props.joined ? "" : undefined} data-joining={props.joining ? "" : undefined}>
      <svg viewBox={`0 0 ${STAGE} 24`} width={STAGE} height="24" aria-hidden="true">
        <line x1="72" y1="12" x2="196" y2="12" pathLength="1" />
        <g>
          <circle cx="72" cy="12" r="11" fill-opacity="0.12" />
          <circle cx="72" cy="12" r="3.6" />
        </g>
        <g class="phone-far">
          <circle cx="196" cy="12" r="11" fill-opacity="0.12" />
          <circle cx="196" cy="12" r="3.6" />
        </g>
      </svg>
      <div class="phone-names">
        <span>This PC</span>
        <span data-truncate>{props.far}</span>
      </div>
    </div>
  );
}
