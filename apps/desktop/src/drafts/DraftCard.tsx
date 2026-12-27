import { type Accessor, createComputed, createEffect, createSignal, For, type JSX, Match, onCleanup, type Setter, Show, Switch } from "solid-js";
import { useConnection } from "../client/connection";
import { ChatIcon } from "../chat/icons";
import { openLink } from "../chat/links";
import { Markdown } from "../chat/Markdown";
import { useMoves } from "../devices/context";
import { isLocal } from "../github/links";
import type { GithubLink } from "../protocol/GithubLink";
import type { IssueDraft } from "../protocol/IssueDraft";
import type { StepStatus } from "../protocol/StepStatus";
import { messageOf } from "../state/app";
import { Button } from "../ui/Button";
import { useDraftsEnv } from "./context";
import { draftsOf } from "./draftsStore";
import { DraftMark, ExternalMark, IssueMark } from "./icons";
import "./drafts.css";

type Open = [Accessor<boolean>, Setter<boolean>];

/**
 * One draft issue. With no draft id yet it stands for Claude's `draft_issue` call; with one it always
 * shows the draft as the core has it now, whoever changed it last.
 */
export function DraftCard(props: {
  draftId?: string;
  draft?: IssueDraft;
  title: string;
  status: StepStatus;
  onOpenIssue(link: GithubLink, projectId: string): void;
  /** Whether the card is open, kept by a caller whose rows come and go, such as the chat's. */
  open?: Open;
}) {
  const drafts = draftsOf(useConnection());
  createComputed(() => {
    if (props.draft !== undefined) drafts.keep(props.draft);
  });
  const id = () => props.draftId ?? props.draft?.id;
  const entry = () => {
    const known = id();
    return known === undefined ? undefined : drafts.entry(known);
  };
  const ready = () => {
    const now = entry();
    return now?.state === "ready" ? now.draft : undefined;
  };
  const failed = () => {
    const now = entry();
    return now?.state === "failed" ? now.message : undefined;
  };
  const working = () => props.status === "pending" || props.status === "running";

  return (
    <Switch>
      <Match when={ready()}>
        {(draft) => <Ready draft={draft()} open={props.open} onOpenIssue={props.onOpenIssue} />}
      </Match>
      <Match when={id() === undefined}>
        <Quiet title={props.title}>{working() ? "Drafting…" : "Couldn't draft this issue"}</Quiet>
      </Match>
      <Match when={entry()?.state === "gone"}>
        <Quiet title={props.title}>This draft is gone</Quiet>
      </Match>
      <Match when={failed()}>
        {(message) => (
          <Quiet
            title={props.title}
            end={
              <Button size="sm" onClick={() => drafts.reload(id()!)}>
                Retry
              </Button>
            }
          >
            {message()}
          </Quiet>
        )}
      </Match>
      <Match when={true}>
        <Quiet title={props.title}>
          <span class="draft-kind">Draft issue</span>
        </Quiet>
      </Match>
    </Switch>
  );
}

/** A card with nothing to open or press. */
function Quiet(props: { title: string; end?: JSX.Element; children: JSX.Element }) {
  return (
    <div class="draft-card draft-quiet">
      <div class="draft-head">
        <DraftMark />
        <span class="draft-title">{props.title}</span>
        <Show when={props.end}>
          <span class="draft-acts">{props.end}</span>
        </Show>
        <span class="draft-meta">{props.children}</span>
      </div>
    </div>
  );
}

function Ready(props: { draft: IssueDraft; open?: Open; onOpenIssue(link: GithubLink, projectId: string): void }) {
  const drafts = draftsOf(useConnection());
  const env = useDraftsEnv();
  const moves = useMoves();
  const [open, setOpen] = props.open ?? createSignal(false);
  const [editing, setEditing] = createSignal(false);
  const [title, setTitle] = createSignal("");
  const [body, setBody] = createSignal("");
  // What the owner did shows at once; the core's reply then takes its place.
  const [saving, setSaving] = createSignal<{ title: string; body: string }>();
  const [busy, setBusy] = createSignal<"post" | "discard">();
  const [problem, setProblem] = createSignal<string>();

  const shown = () => ({ ...props.draft, ...saving() });
  const state = () => (busy() === "discard" ? "discarded" : props.draft.state);
  /** Open to the owner here: the core takes nothing for a draft whose session is on another device or on its way. */
  const live = () => state() === "draft" && moves.placeOf(props.draft.thread_id ?? "") === undefined;
  const repo = () => env.repoOf(props.draft.project_id);
  const afar = () => moves.afar(props.draft.thread_id ?? "");
  const onlyOn = () => env.onlyOn?.(props.draft.project_id);
  /** Where the project's issues are, when Feresa keeps them: with the chat that drafted this one. */
  const keeper = () => (afar() ?? onlyOn())?.name ?? "this PC";
  /** The page shows this device's issues of a project that is on both. */
  const canOpen = (link: GithubLink) => !isLocal(link) || afar() === undefined || afar()!.id === onlyOn()?.id;
  const goesTo = () => {
    if (env.keepsIssues?.(props.draft.project_id)) return `Draft · stays on ${keeper()}`;
    return repo() === undefined ? "Draft" : `Draft · goes to ${repo()}`;
  };
  const wentTo = (link: GithubLink) => {
    if (isLocal(link)) return `Saved on ${keeper()} as #${link.number}`;
    return repo() === undefined ? `Posted as #${link.number}` : `Posted to ${repo()} as #${link.number}`;
  };
  const posted = () => (state() === "posted" ? props.draft.posted : undefined);
  // Posting sends the core's copy, so it waits for an edit to be saved and the save to land.
  const unsaved = () => editing() || saving() !== undefined;
  const postHeld = () => busy() !== undefined || unsaved();
  createEffect(() => {
    if (!unsaved()) return;
    const { id } = props.draft;
    drafts.setEditing(id, true);
    onCleanup(() => drafts.setEditing(id, false));
  });

  function act(kind: "post" | "discard") {
    setBusy(kind);
    setProblem();
    const id = props.draft.id;
    (kind === "post" ? drafts.post(id) : drafts.discard(id)).then(
      () => setBusy(),
      (error: unknown) => {
        setBusy();
        setProblem(messageOf(error));
      },
    );
  }

  function edit() {
    setTitle(shown().title);
    setBody(shown().body);
    setProblem();
    setEditing(true);
  }

  function save() {
    const next = { title: title().trim(), body: body() };
    setSaving(next);
    setEditing(false);
    drafts.update({ draft_id: props.draft.id, ...next }).then(
      () => setSaving(),
      (error: unknown) => {
        setSaving();
        setProblem(messageOf(error));
        if (state() === "draft") setEditing(true);
      },
    );
  }

  const toggle = (event: MouseEvent) => {
    if ((event.target as Element).closest("button, a")) return;
    setOpen((now) => !now);
  };

  return (
    <Show
      when={state() !== "discarded"}
      fallback={
        <div class="draft-card draft-quiet draft-discarded">
          <div class="draft-head">
            <DraftMark />
            <span class="draft-title">{shown().title}</span>
            <span class="draft-meta">Discarded</span>
          </div>
        </div>
      }
    >
      <div class="draft-card" classList={{ "draft-open": open() }}>
        <div class="draft-head draft-toggle" onClick={toggle}>
          <Show when={posted()} fallback={<DraftMark />}>
            <IssueMark state="open" />
          </Show>
          <span class="draft-title">{shown().title}</span>
          <span class="draft-acts">
            <Show when={live()}>
              <Button kind="primary" size="sm" disabled={postHeld()} onClick={() => act("post")}>
                {busy() === "post" ? "Posting…" : "Post"}
              </Button>
            </Show>
            <button
              type="button"
              class="draft-chevron"
              aria-expanded={open()}
              aria-label={open() ? "Hide draft" : "Show draft"}
              onClick={() => setOpen((now) => !now)}
            >
              <ChatIcon name="chev-d" />
            </button>
          </span>
          <span class="draft-meta">
            <Show when={posted()} fallback={<span class="draft-kind">Draft issue</span>}>
              {(link) => (
                <>
                  <span class="draft-number">{`#${link().number}`}</span>
                  <span>{isLocal(link()) ? `On ${keeper()}` : "Posted"}</span>
                </>
              )}
            </Show>
            <For each={shown().labels}>
              {(name) => (
                <span class="draft-label">
                  <i />
                  {name}
                </span>
              )}
            </For>
          </span>
        </div>
        <Show when={problem()}>{(text) => <p class="draft-problem">{text()}</p>}</Show>
        <Show when={open()}>
          <div class="draft-body">
            <Show
              when={editing() && live()}
              fallback={
                <>
                  <div class="draft-text">
                    <Show when={shown().body.trim() !== ""} fallback={<p class="draft-empty">No description</p>}>
                      <Markdown text={shown().body} />
                    </Show>
                  </div>
                  <div class="draft-foot">
                    <Show
                      when={posted()}
                      fallback={
                        <Show when={live()} fallback={<span class="draft-hint">Not posted</span>}>
                          <span class="draft-hint">{goesTo()}</span>
                          <Button kind="ghost" size="sm" disabled={busy() !== undefined} onClick={() => act("discard")}>
                            Discard
                          </Button>
                          <Button kind="ghost" size="sm" disabled={busy() !== undefined} onClick={edit}>
                            <ChatIcon name="edit" />
                            Edit
                          </Button>
                          <Button kind="primary" size="sm" disabled={postHeld()} onClick={() => act("post")}>
                            {busy() === "post" ? "Posting…" : "Post"}
                          </Button>
                        </Show>
                      }
                    >
                      {(link) => (
                        <>
                          <span class="draft-hint">{wentTo(link())}</span>
                          <Show when={!isLocal(link())}>
                            <Button kind="ghost" size="sm" onClick={() => openLink(link().url)}>
                              <ExternalMark />
                              GitHub
                            </Button>
                          </Show>
                          <Show when={canOpen(link())}>
                            <Button size="sm" onClick={() => props.onOpenIssue(link(), props.draft.project_id)}>
                              Open
                            </Button>
                          </Show>
                        </>
                      )}
                    </Show>
                  </div>
                </>
              }
            >
              <div class="draft-edit">
                <input
                  class="draft-field"
                  aria-label="Title"
                  value={title()}
                  onInput={(event) => setTitle(event.currentTarget.value)}
                />
                <textarea
                  class="draft-field draft-area"
                  aria-label="Description"
                  value={body()}
                  onInput={(event) => setBody(event.currentTarget.value)}
                />
              </div>
              <div class="draft-foot">
                <Button kind="ghost" size="sm" onClick={() => setEditing(false)}>
                  Cancel
                </Button>
                <Button size="sm" disabled={title().trim() === ""} onClick={save}>
                  Save
                </Button>
              </div>
            </Show>
          </div>
        </Show>
      </div>
    </Show>
  );
}
