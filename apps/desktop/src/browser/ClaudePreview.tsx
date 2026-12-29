import { createEffect, createSignal, Show } from "solid-js";
import { ClaudeMark } from "../chat/ClaudeMark";
import { ChatIcon } from "../chat/icons";
import type { ClaudeApps } from "../apps/claude";
import type { ClaudeScreens } from "../screen/claude";
import type { ClaudeSimulators } from "../simulator/claude";
import type { ClaudePages } from "./claude";
import type { Pages } from "./pages";
import { shownTitle } from "./site";
import type { ClaudeWork } from "./works";
import "./IconButton.css";
import "./ClaudePreview.css";

/** The page Claude uses, small and live, at the top of the right panel. */
export function ClaudePreview(props: { claude: ClaudePages; pages: Pages; onOpen(page: string): void }) {
  const url = (work: ClaudeWork) => props.pages.of(work.place)?.url ?? "";
  return (
    <Show when={props.claude.previewed()}>
      {(work) => (
        <Preview
          label="Claude's page"
          opens="Open the page"
          claude={props.claude}
          work={work()}
          where={shownTitle({ url: url(work()), title: "" })}
          hint={url(work())}
          onOpen={() => props.onOpen(work().place)}
        />
      )}
    </Show>
  );
}

/** The simulator, the other device's screen or the other app's window that Claude or one of its commands uses, the same way. */
const previewOf = (what: string) => (props: { claude: ClaudeSimulators | ClaudeScreens | ClaudeApps; onOpen(session: string): void }) => (
  <Show when={props.claude.previewed()}>
    {(work) => (
      <Preview
        label={`Claude's ${what}`}
        opens={`Open the ${what}`}
        phone={what === "simulator"}
        claude={props.claude}
        work={work()}
        where={props.claude.nameOf(work().place)}
        onOpen={() => props.onOpen(work().session)}
      />
    )}
  </Show>
);
export const SimulatorPreview = previewOf("simulator");
export const ScreenPreview = previewOf("screen");
export const AppPreview = previewOf("app");

function Preview(props: {
  label: string;
  opens: string;
  phone?: boolean;
  claude: Pick<ClaudePages, "watch" | "picture" | "stop">;
  work: ClaudeWork;
  where: string;
  hint?: string;
  onOpen(): void;
}) {
  props.claude.watch();
  // The last picture of the page before stays until the new page's first one is here.
  const [shown, setShown] = createSignal<string>();
  createEffect(() => {
    const src = props.claude.picture();
    if (src !== undefined) setShown(src);
  });
  return (
    <section class="panel-card claude-preview" aria-label={props.label}>
      <div class="claude-preview-line in-row">
        <ClaudeMark size={16} />
        <span class="claude-preview-what one-line" title={props.work.what}>
          {props.work.what}
        </span>
        <span class="claude-preview-host one-line" title={props.hint ?? props.where}>
          {props.where}
        </span>
        <button type="button" class="page-button claude-preview-stop" aria-label="Stop" title="Stop" onClick={() => props.claude.stop(props.work)}>
          <ChatIcon name="stop" />
        </button>
      </div>
      <button type="button" class="claude-preview-shot" classList={{ "is-phone": props.phone }} aria-label={props.opens} onClick={() => props.onOpen()}>
        <Show when={shown()}>{(src) => <img src={src()} alt="" />}</Show>
      </button>
    </section>
  );
}
