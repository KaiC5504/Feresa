import { createEffect, createSignal, For, on, onMount, Show } from "solid-js";
import type { GithubLink } from "../protocol/GithubLink";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import { messageOf } from "../state/app";
import { GhIcon } from "./icons";
import { MarkdownField } from "./MarkdownField";
import { Crumb, Problem, SkeletonRows } from "./parts";
import type { GithubStore } from "./store";

/** Asked first from the page's New pull request: which session's branch to send. */
export function PickSession(props: {
  store: GithubStore;
  project: Project;
  sessions: Session[];
  onBack(): void;
  onPick(sessionId: string): void;
}) {
  onMount(() => props.store.loadMeta(props.project.id));
  const base = () => props.store.meta(props.project.id)?.value?.default_branch ?? "main";
  // A session that already has a pull request would push to it and open a second one; one on another
  // device has its branch there.
  const candidates = () =>
    props.sessions.filter(
      (s) =>
        s.project_id === props.project.id &&
        !s.archived &&
        s.place === undefined &&
        s.pull === undefined &&
        s.branch !== undefined &&
        s.branch !== base(),
    );
  return (
    <div class="gh-scroll">
      <div class="gh-in">
        <Crumb kind="pull" project={props.project.name} onBack={props.onBack} />
        <h2 class="gh-item-title gh-form-title">New pull request</h2>
        <Show
          when={candidates().length > 0}
          fallback={<p class="gh-note">No session of {props.project.name} has a branch of its own. Start one in a worktree first.</p>}
        >
          <p class="gh-field-label">Which session's branch?</p>
          <ul class="gh-sessions" aria-label="Sessions">
            <For each={candidates()}>
              {(session) => (
                <li>
                  <button type="button" class="gh-session" onClick={() => props.onPick(session.id)}>
                    <GhIcon name="pr" />
                    <span class="gh-session-title">{session.title}</span>
                    <span class="gh-mono">{session.branch}</span>
                  </button>
                </li>
              )}
            </For>
          </ul>
        </Show>
      </div>
    </div>
  );
}

/** A pull request from a session's branch: what is pushed first, then title, description and Draft. */
export function NewPull(props: {
  store: GithubStore;
  project: Project;
  session?: Session;
  sessionId: string;
  onBack(): void;
  onOpen(link: GithubLink): void;
}) {
  const load = () => props.store.preview(props.sessionId);
  const preview = () => load()?.value;
  const [title, setTitle] = createSignal<string>();
  const [body, setBody] = createSignal<string>();
  const [draft, setDraft] = createSignal(false);
  const [creating, setCreating] = createSignal(false);
  const [problem, setProblem] = createSignal<string>();
  onMount(() => props.store.loadPreview(props.sessionId));

  // A branch that already has an open pull request goes straight to it.
  createEffect(
    on(
      () => (load()?.state === "ready" ? preview()?.existing : undefined),
      (existing) => {
        if (existing !== undefined) props.onOpen(existing);
      },
    ),
  );

  async function create() {
    const p = preview();
    if (p === undefined) return;
    setCreating(true);
    setProblem();
    try {
      const link = await props.store.createPull(props.project.id, {
        session_id: props.sessionId,
        base: p.base,
        title: (title() ?? p.title).trim(),
        body: body() ?? p.body,
        draft: draft(),
      });
      props.onOpen(link);
    } catch (error) {
      setProblem(messageOf(error));
    } finally {
      setCreating(false);
    }
  }

  return (
    <div class="gh-scroll">
      <div class="gh-in">
        <Crumb kind="pull" project={props.project.name} onBack={props.onBack} />
        <h2 class="gh-item-title gh-form-title">New pull request</h2>
        <Show when={load()?.state === "failed" && load()?.message}>
          {(message) => <Problem message={message()} onRetry={() => props.store.loadPreview(props.sessionId)} />}
        </Show>
        <Show when={preview()} fallback={<Show when={load()?.state !== "failed"}><SkeletonRows count={3} /></Show>}>
          {(p) => (
            <>
              <div class="gh-branches">
                <span class="gh-branch-chip">
                  <GhIcon name="pr" />
                  {p().branch}
                </span>
                into
                <span class="gh-branch-chip">{p().base}</span>
                <Show when={props.session}>{(session) => <span class="gh-hint">from the session {session().title}</span>}</Show>
              </div>
              <div class="gh-form">
                <div class="gh-card">
                  <div class="gh-push">
                    <Show
                      when={p().ahead > 0}
                      fallback={<p class="gh-empty-body">This branch has nothing that {p().base} does not.</p>}
                    >
                      <Show when={p().to_push.length > 0} fallback={<p class="gh-empty-body">GitHub has every commit already.</p>}>
                        <h3>Pushed to GitHub first</h3>
                        <For each={p().to_push}>
                          {(commit) => (
                            <div class="gh-push-commit">
                              <span class="gh-mono">{commit.sha.slice(0, 7)}</span>
                              {commit.headline}
                            </div>
                          )}
                        </For>
                      </Show>
                    </Show>
                  </div>
                  <Show when={p().uncommitted > 0}>
                    <div class="gh-warn">
                      <GhIcon name="note" />
                      {p().uncommitted === 1
                        ? "1 file is changed but not committed. It is not part of the pull request."
                        : `${p().uncommitted} files are changed but not committed. They are not part of the pull request.`}
                    </div>
                  </Show>
                </div>
                <label>
                  <span class="gh-field-label">Title</span>
                  <input class="gh-input" value={title() ?? p().title} onInput={(event) => setTitle(event.currentTarget.value)} />
                </label>
                <div>
                  <span class="gh-field-label">Description</span>
                  <MarkdownField label="Description" tall value={body() ?? p().body} onInput={setBody} />
                </div>
                <div class="gh-foot">
                  <Show when={problem()}>{(message) => <span class="gh-error">{message()}</span>}</Show>
                  <label class="gh-draft-check">
                    <input type="checkbox" checked={draft()} onChange={(event) => setDraft(event.currentTarget.checked)} />
                    Draft
                  </label>
                  <button type="button" class="gh-pill gh-ghost" onClick={() => props.onBack()}>
                    Cancel
                  </button>
                  <button
                    type="button"
                    class="gh-pill gh-primary"
                    disabled={p().ahead === 0 || (title() ?? p().title).trim() === "" || creating()}
                    onClick={() => void create()}
                  >
                    {creating() ? "Pushing…" : "Push and create"}
                  </button>
                </div>
              </div>
            </>
          )}
        </Show>
      </div>
    </div>
  );
}
