import { createEffect, createSignal, Show } from "solid-js";
import { ClaudeMark } from "../chat/ClaudeMark";
import { ChatIcon } from "../chat/icons";
import type { ClaudePages, ClaudeWork } from "./claude";
import type { Pages } from "./pages";
import { shownTitle } from "./site";
import "./ClaudePreview.css";

/** The page Claude uses, small and live, at the top of the right panel. */
export function ClaudePreview(props: { claude: ClaudePages; pages: Pages; onOpen(page: string): void }) {
  return <Show when={props.claude.previewed()}>{(work) => <Preview {...props} work={work()} />}</Show>;
}

function Preview(props: { work: ClaudeWork; claude: ClaudePages; pages: Pages; onOpen(page: string): void }) {
  props.claude.watch();
  const url = () => props.pages.of(props.work.page)?.url ?? "";
  // The last picture of the page before stays until the new page's first one is here.
  const [shown, setShown] = createSignal<string>();
  createEffect(() => {
    const src = props.claude.picture();
    if (src !== undefined) setShown(src);
  });
  return (
    <section class="panel-card claude-preview" aria-label="Claude's page">
      <div class="claude-preview-line">
        <ClaudeMark size={16} />
        <span class="claude-preview-what" title={props.work.what}>
          {props.work.what}
        </span>
        <span class="claude-preview-host" title={url()}>
          {shownTitle({ url: url(), title: "" })}
        </span>
        <button type="button" class="claude-preview-stop" aria-label="Stop" title="Stop" onClick={() => props.claude.stop(props.work)}>
          <ChatIcon name="stop" />
        </button>
      </div>
      <button type="button" class="claude-preview-shot" aria-label="Open the page" onClick={() => props.onOpen(props.work.page)}>
        <Show when={shown()}>{(src) => <img src={src()} alt="" />}</Show>
      </button>
    </section>
  );
}
