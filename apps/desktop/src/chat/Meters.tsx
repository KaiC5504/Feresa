import { createMemo, createSignal, For, type JSX, onCleanup, Show } from "solid-js";
import { useConnection } from "../client/connection";
import type { ContextCategory } from "../protocol/ContextCategory";
import type { RateLimit } from "../protocol/RateLimit";
import { type ContextStore, type ContextUse, contextUse, createContextStore, rows, shortTokens } from "./contextStore";
import type { ThreadStore } from "./threadStore";
import "./Meters.css";

// The plan's own limits. The other windows Claude Code reports (overage, per model) are parts of
// these, and showing them beside the limits reads as more limits than the plan has.
const SHORT_NAMES: Record<string, string> = { "5-hour limit": "5h", "Weekly limit": "Week" };

const shownLimits = (limits: RateLimit[]) => limits.filter((limit) => limit.label in SHORT_NAMES);

/** The account's limits to keep after a report: a report with none of them keeps the ones before. */
export function keepLimits(before: RateLimit[] | undefined, reported: RateLimit[]): RateLimit[] | undefined {
  const shown = shownLimits(reported);
  return shown.length > 0 ? shown : before;
}

const CONTEXT = "context";

/** The chat's context and the account's limits, each a small bar that opens to its details. */
export function Meters(props: { store: Pick<ThreadStore, "thread" | "meta">; limits?: RateLimit[] }) {
  const conn = useConnection();
  const threadId = createMemo(() => props.store.thread()?.id);
  const report = createMemo(() => {
    const id = threadId();
    return id === undefined ? undefined : createContextStore(conn, id);
  });
  const context = createMemo(() => contextUse(props.store.meta()));
  const limits = createMemo(() => shownLimits(props.limits ?? props.store.meta().rate_limits));

  /** `CONTEXT` or a limit's label. */
  const [open, setOpen] = createSignal<string>();
  const openLimit = () => limits().find((limit) => limit.label === open());
  let root!: HTMLDivElement;
  const onOutside = (event: PointerEvent) => {
    if (!root.contains(event.target as Node)) close();
  };
  function close() {
    setOpen(undefined);
    document.removeEventListener("pointerdown", onOutside);
  }
  function toggle(meter: string) {
    if (open() === meter) return close();
    setOpen(meter);
    document.addEventListener("pointerdown", onOutside);
    if (meter === CONTEXT) void report()?.refresh();
  }
  onCleanup(() => document.removeEventListener("pointerdown", onOutside));

  return (
    <Show when={context() !== undefined || limits().length > 0}>
      <div
        class="meters"
        ref={root}
        onKeyDown={(event) => {
          if (event.key !== "Escape" || open() === undefined) return;
          event.stopPropagation();
          root.querySelector<HTMLElement>('[aria-expanded="true"]')?.focus();
          close();
        }}
        onFocusOut={(event) => {
          if (event.relatedTarget instanceof Node && !root.contains(event.relatedTarget)) close();
        }}
      >
        <Show when={context()}>
          {(use) => (
            <Meter
              name={`Context: ${use().used} / ${use().limit}`}
              title="Context"
              percent={use().percent}
              open={open() === CONTEXT}
              onClick={() => toggle(CONTEXT)}
            >
              {use().used}
              <span class="meter-of"> / {use().limit}</span>
            </Meter>
          )}
        </Show>
        <For each={limits().map((limit) => limit.label)}>
          {(label) => (
            <Show when={limits().find((limit) => limit.label === label)}>
              {(limit) => (
                <Meter title={label} percent={limit().used_percent} open={open() === label} onClick={() => toggle(label)}>
                  {SHORT_NAMES[label]} {Math.round(limit().used_percent)}%
                </Meter>
              )}
            </Show>
          )}
        </For>
        <Show when={open() === CONTEXT && context()}>{(use) => <ContextDetails use={use()} store={report()} />}</Show>
        <Show when={openLimit()}>
          {(limit) => (
            <div class="popover meter-pop" role="dialog" aria-label={limit().label}>
              <p class="meter-pop-title">
                Claude · {limit().label}: {Math.round(limit().used_percent)}%
              </p>
              <Show when={limit().resets_ms}>{(at) => <p>Resets {resetText(at())}</p>}</Show>
            </div>
          )}
        </Show>
      </div>
      <span class="composer-where-sep" />
    </Show>
  );
}

function Meter(props: { name?: string; title: string; percent: number; open: boolean; onClick(): void; children: JSX.Element }) {
  return (
    <button
      type="button"
      class="meter"
      aria-label={props.name}
      title={props.title}
      aria-haspopup="dialog"
      aria-expanded={props.open}
      onClick={props.onClick}
    >
      <span class="meter-bar">
        <i style={{ width: `${Math.min(100, props.percent)}%` }} />
      </span>
      <span>{props.children}</span>
    </button>
  );
}

function ContextDetails(props: { use: ContextUse; store?: ContextStore }) {
  return (
    <div class="popover meter-pop" role="dialog" aria-label="Context">
      <p class="meter-pop-title meter-row">
        <span>
          Context: {props.use.used} of {props.use.limit} tokens
        </span>
        <span>{Math.round(props.use.percent)}%</span>
      </p>
      <Show when={props.store?.problem()}>{(text) => <p>{text()}</p>}</Show>
      <Show when={props.store?.loading() && props.store.report() === undefined}>
        <p>Reading the context…</p>
      </Show>
      <Show when={props.store?.report()}>
        {(report) => (
          <>
            <Categories label="What uses it" items={report().categories} />
            <Show when={report().breakdown.length > 0}>
              <p class="meter-sub">Messages</p>
              <Categories label="Messages" items={report().breakdown} />
            </Show>
          </>
        )}
      </Show>
    </div>
  );
}

function Categories(props: { label: string; items: ContextCategory[] }) {
  return (
    <div role="list" aria-label={props.label}>
      <For each={rows(props.items)}>
        {(row) => (
          <div class="meter-category" role="listitem">
            <div class="meter-row">
              <span data-truncate>{row.name}</span>
              <span>{shortTokens(row.tokens)}</span>
            </div>
            <div class="meter-share">
              <i style={{ width: `${row.share * 100}%` }} />
            </div>
          </div>
        )}
      </For>
    </div>
  );
}

function resetText(ms: number) {
  return new Date(ms).toLocaleString(undefined, { weekday: "short", hour: "numeric", minute: "2-digit" });
}
