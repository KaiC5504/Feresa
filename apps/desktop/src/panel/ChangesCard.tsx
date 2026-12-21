import { Show } from "solid-js";
import { useConnection } from "../client/connection";
import { Counts } from "../chat/DiffView";
import type { ChangedFile } from "../protocol/ChangedFile";
import type { GithubLink } from "../protocol/GithubLink";
import type { Session } from "../protocol/Session";
import { createChangesStore } from "./changesStore";
import { GithubRow } from "./GithubCards";
import "./panel.css";

/**
 * The totals, which open every changed file in one tab (`onOpen("*")`). Once the session's branch has
 * a pull request the card shows that instead, since its changes are on the pull request.
 */
export function ChangesCard(props: {
  sessionId: string;
  session?: Session;
  /** The core is still making the session, so there is nothing to ask about yet. */
  making?: boolean;
  /** The session's turns ended so far, from the panel's one counter. */
  turns: number;
  onOpen(path: string): void;
  onOpenGithub?(link: GithubLink): void;
}) {
  // Keyed on the number, as every session update brings a fresh link object.
  return (
    <Show when={props.session?.pull?.number} keyed fallback={<Totals sessionId={props.sessionId} making={props.making} onOpen={props.onOpen} />}>
      {(_number) => (
        <PullCard
          projectId={props.session!.project_id}
          link={props.session!.pull!}
          turns={props.turns}
          onOpen={(link) => props.onOpenGithub?.(link)}
        />
      )}
    </Show>
  );
}

function PullCard(props: { projectId: string; link: GithubLink; turns: number; onOpen(link: GithubLink): void }) {
  return (
    <section class="panel-card" aria-label="Pull request">
      <h2 class="panel-sec">
        <span>Pull request</span>
      </h2>
      <div class="panel-gh-rows">
        <GithubRow link={props.link} projectId={props.projectId} turns={props.turns} onOpen={props.onOpen} />
      </div>
    </section>
  );
}

function Totals(props: { sessionId: string; making?: boolean; onOpen(path: string): void }) {
  const store = props.making ? undefined : createChangesStore(useConnection(), props.sessionId);
  const changes = () => store?.changes();
  const files = () => changes()?.files ?? [];
  const sum = (of: (file: ChangedFile) => number) => files().reduce((total, file) => total + of(file), 0);
  return (
    <section class="panel-card" aria-label="Changes">
      <h2 class="panel-sec">
        <span>Changes</span>
        <span class="panel-count">{files().length}</span>
        <Show when={changes()?.is_git && changes()?.base}>
          {(base) => <span class="panel-base">{base()}</span>}
        </Show>
      </h2>
      <Show when={store?.problem()}>{(text) => <p class="panel-reset">{text()}</p>}</Show>
      <Show when={changes()}>
        {(changes) => (
          <Show
            when={changes().is_git}
            fallback={<p class="panel-reset">This folder is not a git repository</p>}
          >
            <Show when={files().length > 0} fallback={<p class="panel-reset">No changes</p>}>
              <div class="panel-gh-rows">
                <button
                  type="button"
                  class="panel-gh-row panel-totals"
                  title="Review changes"
                  aria-label={`Review changes, +${sum((f) => f.added)} −${sum((f) => f.removed)}`}
                  onClick={() => props.onOpen("*")}
                >
                  <Counts added={sum((f) => f.added)} removed={sum((f) => f.removed)} />
                  <svg class="icon panel-go" viewBox="0 0 24 24" aria-hidden="true">
                    <path d="m9 6 6 6-6 6" />
                  </svg>
                </button>
              </div>
            </Show>
          </Show>
        )}
      </Show>
    </section>
  );
}
