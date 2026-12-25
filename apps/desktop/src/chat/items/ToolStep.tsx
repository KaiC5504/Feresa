import { createEffect, createMemo, createSignal, Match, on, onCleanup, Show, Switch } from "solid-js";
import type { ToolKind } from "../../protocol/ToolKind";
import type { ToolResult } from "../../protocol/ToolResult";
import { Counts, DiffView } from "../DiffView";
import { namedFile } from "../../files/names";
import { ChatIcon, type ChatIconName } from "../icons";
import { namedPage } from "../links";
import { useLocalPages, useOpenUrl } from "../linksContext";
import { shownPath } from "../paths";
import { heldReason } from "../runs";
import { Fold } from "./Fold";
import { bodyOf, foldState, type ItemProps, shownStatus, stepStatusText } from "./shared";

const icons: Record<ToolKind, ChatIconName> = {
  command: "terminal",
  read: "file",
  edit: "edit",
  write: "edit",
  search: "search",
  web_fetch: "globe",
  web_search: "globe",
  mcp: "plug",
  other: "tool",
};

export function seconds(ms: number) {
  return ms < 1000 ? `${(ms / 1000).toFixed(2)} s` : `${(ms / 1000).toFixed(1)} s`;
}

/** "30 s", "1 min 5 s". */
export function elapsed(totalSeconds: number) {
  const minutes = Math.floor(totalSeconds / 60);
  const rest = totalSeconds % 60;
  if (minutes === 0) return `${rest} s`;
  return rest === 0 ? `${minutes} min` : `${minutes} min ${rest} s`;
}

/** Kinds whose detail is a path. */
const PATH_KINDS = new Set<ToolKind>(["read", "edit", "write", "search"]);
/** Of those, the ones whose path is the file itself. */
const FILE_KINDS = new Set<ToolKind>(["read", "edit", "write"]);

export function ToolStep(props: ItemProps) {
  const body = bodyOf(props.item, "tool_step");
  const detail = () => {
    const full = body().detail;
    return full !== undefined && PATH_KINDS.has(body().kind) ? shownPath(full, props.store.workdir()) : full;
  };
  const page = createMemo(() => {
    const { kind, detail } = body();
    return detail !== undefined && FILE_KINDS.has(kind) ? (namedPage(detail) ?? (namedFile(detail) && detail)) : undefined;
  });
  const finishedPage = createMemo(() => (body().status === "done" ? page() : undefined));
  const [address, setAddress] = createSignal<string>();
  const findPages = useLocalPages();
  createEffect(
    on(finishedPage, (path) => {
      setAddress(undefined);
      if (path === undefined) return;
      let current = true;
      onCleanup(() => (current = false));
      void findPages([path]).then(([found]) => {
        if (current) setAddress(found ?? undefined);
      });
    }),
  );
  const result = () => body().result;
  const resultOf = <T extends ToolResult["type"]>(type: T) => {
    const out = result();
    return out?.type === type ? (out as Extract<ToolResult, { type: T }>) : undefined;
  };

  const end = () => {
    const step = body();
    if (step.status !== "done") {
      const status = shownStatus(step);
      const label = step.status === "running" && step.elapsed_s !== undefined ? elapsed(step.elapsed_s) : stepStatusText[status];
      return <span class={`step-status step-${status}`}>{label}</span>;
    }
    const out = step.result;
    if (out?.type === "diff") {
      const added = out.files.reduce((sum, f) => sum + f.added, 0);
      const removed = out.files.reduce((sum, f) => sum + f.removed, 0);
      return <Counts added={added} removed={removed} />;
    }
    if (out?.type === "command" && out.exit_code !== undefined && out.exit_code !== 0) return `Exit ${out.exit_code}`;
    return step.duration_ms === undefined ? "" : seconds(step.duration_ms);
  };

  return (
    <Fold
      open={foldState(props)}
      class="step"
      icon={<ChatIcon name={icons[body().kind]} />}
      label={
        <>
          {body().title}
          <Show when={detail()}>
            {(detail) => (
              <>
                {" "}
                <Show when={address()} fallback={<code>{detail()}</code>}>
                  {(address) => <PageLink address={address()} path={detail()} />}
                </Show>
              </>
            )}
          </Show>
        </>
      }
      end={end()}
      title={body().detail !== undefined && PATH_KINDS.has(body().kind) ? body().detail : undefined}
      disabled={result() === undefined}
      mayHoldLink={page() !== undefined}
    >
      <Switch>
        <Match when={resultOf("diff")}>{(out) => <DiffView files={out().files} workdir={props.store.workdir()} />}</Match>
        <Match when={resultOf("command")}>{(out) => <Output text={out().output} truncated={out().truncated} />}</Match>
        <Match when={resultOf("text")}>{(out) => <Output text={out().text} truncated={out().truncated} />}</Match>
        <Match when={heldReason(body())}>{(why) => <p class="step-held">{why()}</p>}</Match>
        <Match when={resultOf("error")}>{(out) => <p class="step-error">{out().message}</p>}</Match>
      </Switch>
    </Fold>
  );
}

function PageLink(props: { address: string; path: string }) {
  const openUrl = useOpenUrl();
  const onClick = (event: MouseEvent) => {
    event.preventDefault();
    if (event.type === "click") openUrl(props.address, { outside: event.ctrlKey });
  };
  return (
    <a href={props.address} onClick={onClick} onAuxClick={onClick}>
      <code>{props.path}</code>
    </a>
  );
}

/** Laying out more text than this when a step opens would stall the page. */
const MAX_OUTPUT = 200_000;

function Output(props: { text: string; truncated: boolean }) {
  return (
    <>
      <pre class="step-output">{props.text === "" ? "No output." : props.text.slice(0, MAX_OUTPUT)}</pre>
      <Show when={props.truncated || props.text.length > MAX_OUTPUT}>
        <p class="step-note">The output was cut short.</p>
      </Show>
    </>
  );
}
