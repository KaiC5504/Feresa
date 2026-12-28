import { createMemo, createResource, createSignal, For, Match, Show, Switch } from "solid-js";
import { Button } from "../../ui/Button";
import { IconButton } from "../IconButton";
import { plain, shownBytes } from "../site";
import type { Network, Request } from "./network";
import type { Headers } from "./protocol";
import { FilterBox } from "./ToolsPanel";

const TYPES = {
  all: ["All", () => true],
  data: ["Data", (type: string) => ["fetch", "xhr", "websocket", "eventsource"].includes(type)],
  document: ["Pages", (type: string) => type === "document"],
  script: ["Scripts", (type: string) => type === "script"],
  stylesheet: ["Styles", (type: string) => type === "stylesheet"],
  image: ["Images", (type: string) => type === "image"],
} as const;
type Type = keyof typeof TYPES;
const MOST_TEXT = 200_000;

const nameOf = (url: string) => {
  const at = URL.canParse(url) ? new URL(url) : undefined;
  if (at === undefined || at.protocol === "data:") return url.slice(0, 60);
  return plain((at.pathname.split("/").filter(Boolean).pop() ?? at.host) + at.search);
};
const isBad = (request: Request) => request.failed !== undefined || (request.status ?? 0) >= 400;
const status = (request: Request) => request.failed ?? (request.status === undefined ? "…" : String(request.status || "ok"));
const time = (request: Request) => {
  if (request.ended === undefined) return "";
  const ms = (request.ended - request.started) * 1_000;
  return ms < 1_000 ? `${Math.max(1, Math.round(ms))} ms` : `${(ms / 1_000).toFixed(1)} s`;
};

export function NetworkPane(props: { network: Network; onReload(): void }) {
  const [filter, setFilter] = createSignal("");
  const [type, setType] = createSignal<Type>("all");
  const [picked, setPicked] = createSignal<string>();
  const shown = createMemo(() => {
    const words = filter().trim().toLowerCase();
    return props.network.requests().filter((request) => TYPES[type()][1](request.type) && request.url.toLowerCase().includes(words));
  });
  const open = () => props.network.requests().find((request) => request.key === picked());
  return (
    <div class="tools-pane">
      <div class="tools-bar">
        <IconButton icon="clear" label="Clear the requests" onClick={() => props.network.clear()} />
        <FilterBox label="Filter requests" value={filter()} onInput={setFilter} />
        <div class="tools-levels" role="group" aria-label="Requests shown">
          <For each={Object.entries(TYPES) as [Type, (typeof TYPES)[Type]][]}>
            {([which, [name]]) => (
              <button type="button" class="tools-level" aria-pressed={type() === which} onClick={() => setType(which)}>
                {name}
              </button>
            )}
          </For>
        </div>
      </div>
      <div class="tools-split">
        <div class="tools-list net-list" classList={{ "net-narrow": open() !== undefined }}>
          <Show
            when={props.network.requests().length > 0}
            fallback={
              <div class="tools-empty">
                <p>Requests show from here on.</p>
                <Button size="sm" onClick={() => props.onReload()}>
                  Reload the page
                </Button>
              </div>
            }
          >
            <For each={shown()} fallback={<p class="tools-empty">No request matches.</p>}>
              {(request) => (
                <button
                  type="button"
                  class="net-row"
                  data-bad={isBad(request) ? "" : undefined}
                  aria-pressed={picked() === request.key}
                  title={plain(request.url)}
                  onClick={() => setPicked(picked() === request.key ? undefined : request.key)}
                >
                  <span class="net-status">{status(request)}</span>
                  <span class="net-method">{request.method}</span>
                  <span class="net-name">{nameOf(request.url)}</span>
                  <span class="net-type">{request.type}</span>
                  <span class="net-size">{request.size === undefined ? "" : shownBytes(request.size)}</span>
                  <span class="net-time">{time(request)}</span>
                </button>
              )}
            </For>
          </Show>
        </div>
        <Show when={open()} keyed>
          {(request) => <Details request={request} network={props.network} onClose={() => setPicked()} />}
        </Show>
      </div>
    </div>
  );
}

function Details(props: { request: Request; network: Network; onClose(): void }) {
  const [part, setPart] = createSignal<"headers" | "answer">("headers");
  const isDone = () => props.request.ended !== undefined && props.request.failed === undefined;
  const [answer] = createResource(
    () => part() === "answer" && isDone(),
    async () => (await props.network.answer(props.request)) ?? null,
  );
  const [body] = createResource(
    () => props.request.hasBody,
    async () => (await props.network.body(props.request)) ?? null,
  );
  return (
    <div class="net-details">
      <div class="tools-bar">
        <div class="tools-levels" role="group" aria-label="Request">
          <button type="button" class="tools-level" aria-pressed={part() === "headers"} onClick={() => setPart("headers")}>
            Headers
          </button>
          <button type="button" class="tools-level" aria-pressed={part() === "answer"} onClick={() => setPart("answer")}>
            Response
          </button>
        </div>
        <span class="tools-room" />
        <IconButton icon="close" label="Close the request" onClick={() => props.onClose()} />
      </div>
      <div class="tools-list net-text">
        <Switch>
          <Match when={part() === "headers"}>
            <p class="net-url">{plain(props.request.url)}</p>
            <p class="net-line">
              {props.request.method} · {status(props.request)} {props.request.statusText}
            </p>
            <HeaderList title="Response headers" headers={props.request.got} />
            <HeaderList title="Request headers" headers={props.request.sent} />
            <Show when={body()}>
              {(sent) => (
                <>
                  <h3>Request body</h3>
                  <pre>{shownBody(sent())}</pre>
                </>
              )}
            </Show>
          </Match>
          <Match when={!isDone()}>
            <p class="tools-empty">{props.request.failed ?? "No response yet."}</p>
          </Match>
          <Match when={answer.loading}>
            <p class="tools-empty">Reading…</p>
          </Match>
          <Match when={answer()}>
            {(got) => {
              const found = got();
              return "image" in found ? <img class="net-image" src={found.image} alt="" /> : <pre>{shownBody(found.text) || "Empty."}</pre>;
            }}
          </Match>
          <Match when={true}>
            <p class="tools-empty">The browser does not have this response as text.</p>
          </Match>
        </Switch>
      </div>
    </div>
  );
}

function shownBody(text: string): string {
  if (/^\s*[[{]/.test(text) && text.length <= MOST_TEXT) {
    try {
      return JSON.stringify(JSON.parse(text), null, 2);
    } catch {
      // Shown as it came.
    }
  }
  return text.length > MOST_TEXT ? `${text.slice(0, MOST_TEXT)}…` : text;
}

function HeaderList(props: { title: string; headers?: Headers }) {
  return (
    <Show when={props.headers}>
      {(headers) => (
        <>
          <h3>{props.title}</h3>
          <dl class="net-headers">
            <For each={Object.entries(headers())}>
              {([name, value]) => (
                <>
                  <dt>{plain(name)}</dt>
                  <dd>{plain(value)}</dd>
                </>
              )}
            </For>
          </dl>
        </>
      )}
    </Show>
  );
}
