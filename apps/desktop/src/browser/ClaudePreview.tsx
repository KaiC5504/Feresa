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

/** The simulator Claude or one of its commands uses, the same way. */
export function SimulatorPreview(props: { claude: ClaudeSimulators; onOpen(session: string): void }) {
  return (
    <Show when={props.claude.previewed()}>
      {(work) => (
        <Preview
          label="Claude's simulator"
          opens="Open the simulator"
          phone
          claude={props.claude}
          work={work()}
          where={props.claude.nameOf(work().place)}
          onOpen={() => props.onOpen(work().session)}
        />
      )}
    </Show>
  );
}

/** Another device's screen that Claude uses, the same way. */
export function ScreenPreview(props: { claude: ClaudeScreens; onOpen(session: string): void }) {
  return (
    <Show when={props.claude.previewed()}>
      {(work) => (
        <Preview
          label="Claude's screen"
          opens="Open the screen"
          claude={props.claude}
          work={work()}
          where={props.claude.nameOf(work().place)}
          onOpen={() => props.onOpen(work().session)}
        />
      )}
    </Show>
  );
}

/** Another app's window that Claude or one of its commands uses, the same way. */
export function AppPreview(props: { claude: ClaudeApps; onOpen(session: string): void }) {
  return (
    <Show when={props.claude.previewed()}>
      {(work) => (
        <Preview
          label="Claude's app"
          opens="Open the app"
          claude={props.claude}
          work={work()}
          where={props.claude.nameOf(work().session)}
          onOpen={() => props.onOpen(work().session)}
        />
      )}
    </Show>
  );
}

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
      <div class="claude-preview-line">
        <ClaudeMark size={16} />
        <span class="claude-preview-what" title={props.work.what}>
          {props.work.what}
        </span>
        <span class="claude-preview-host" title={props.hint ?? props.where}>
          {props.where}
        </span>
        <button type="button" class="claude-preview-stop" aria-label="Stop" title="Stop" onClick={() => props.claude.stop(props.work)}>
          <ChatIcon name="stop" />
        </button>
      </div>
      <button type="button" class="claude-preview-shot" classList={{ "is-phone": props.phone }} aria-label={props.opens} onClick={() => props.onOpen()}>
        <Show when={shown()}>{(src) => <img src={src()} alt="" />}</Show>
      </button>
    </section>
  );
}
