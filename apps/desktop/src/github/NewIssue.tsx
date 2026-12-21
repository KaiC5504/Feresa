import { createSignal, For, onMount, Show } from "solid-js";
import { ClaudeMark } from "../chat/ClaudeMark";
import { Menu, type Point } from "../flows/Menu";
import type { GithubLink } from "../protocol/GithubLink";
import type { Project } from "../protocol/Project";
import { messageOf } from "../state/app";
import { GhIcon } from "./icons";
import { MarkdownField } from "./MarkdownField";
import { Crumb, labelColor } from "./parts";
import type { GithubStore } from "./store";

type Form = { title: string; body: string; labels: string[]; assignees: string[] };
/** The form, the words for Claude, the name of Claude's run while it writes, and the last thing that failed. */
type Page = { form: Form; ask: string; writing?: string; problem?: string };

const EMPTY: Page = { form: { title: "", body: "", labels: [], assignees: [] }, ask: "" };

// Each project's page stays until the window closes, so leaving it loses nothing and Claude's
// answer still lands when it comes while the owner is elsewhere.
const [pages, setPages] = createSignal<Readonly<Record<string, Page>>>({});

const pageOf = (projectId: string) => pages()[projectId] ?? EMPTY;
const keep = (projectId: string, part: Partial<Page>) =>
  setPages((all) => ({ ...all, [projectId]: { ...(all[projectId] ?? EMPTY), ...part } }));

/** Drops every project's page, as a new window starts without them. */
export function forgetNewIssuePages() {
  setPages({});
}

function Picker(props: {
  name: "Labels" | "Assignees";
  one: string;
  all: { name: string; color?: string }[];
  picked: string[];
  onChange(picked: string[]): void;
}) {
  const [at, setAt] = createSignal<Point>();
  const colorOf = (name: string) => props.all.find((x) => x.name === name)?.color;
  return (
    <div>
      <span class="gh-field-label">{props.name}</span>
      <div class="gh-picker" role="group" aria-label={props.name}>
        <For each={props.picked}>
          {(name) => (
            <span class="gh-picked">
              <Show when={colorOf(name)}>{(color) => <i style={{ background: labelColor(color()) }} />}</Show>
              {name}
              <button type="button" aria-label={`Remove ${name}`} onClick={() => props.onChange(props.picked.filter((x) => x !== name))}>
                <GhIcon name="cross" />
              </button>
            </span>
          )}
        </For>
        <button
          type="button"
          class="gh-add-chip"
          aria-label={`Add ${props.one}`}
          aria-haspopup="menu"
          disabled={props.all.length === 0}
          onClick={(event) => {
            const box = event.currentTarget.getBoundingClientRect();
            setAt({ x: box.left, y: box.bottom + 6 });
          }}
        >
          <GhIcon name="tag" />
          Add
        </button>
      </div>
      <Show when={at()}>
        {(point) => (
          <Menu
            at={point()}
            label={props.name}
            many
            entries={props.all.map((x) => ({
              label: x.name,
              checked: props.picked.includes(x.name),
              onSelect: () =>
                props.onChange(props.picked.includes(x.name) ? props.picked.filter((n) => n !== x.name) : [...props.picked, x.name]),
            }))}
            onClose={() => setAt()}
          />
        )}
      </Show>
    </div>
  );
}

/**
 * A new issue in place of the list: title, Markdown description, labels and assignees from the
 * project, or Claude writes them from the owner's words.
 */
export function NewIssue(props: { store: GithubStore; project: Project; onBack(): void; onCreated(link: GithubLink): void }) {
  const [creating, setCreating] = createSignal(false);
  const page = () => pageOf(props.project.id);
  const form = () => page().form;
  const writing = () => page().writing !== undefined;
  const meta = () => props.store.meta(props.project.id)?.value;
  onMount(() => props.store.loadMeta(props.project.id));

  const change = (part: Partial<Form>) => keep(props.project.id, { form: { ...form(), ...part } });

  async function write() {
    const projectId = props.project.id;
    const text = page().ask.trim();
    if (text === "" || writing() || creating()) return;
    const run = crypto.randomUUID();
    keep(projectId, { writing: run, problem: undefined });
    try {
      const written = await props.store.writeIssue(projectId, run, text);
      if (pageOf(projectId).writing !== run) return;
      const known = props.store.meta(projectId)?.value?.labels.map((label) => label.name);
      const labels = known === undefined ? written.labels : written.labels.filter((name) => known.includes(name));
      keep(projectId, {
        form: { ...pageOf(projectId).form, title: written.title, body: written.body, labels },
        ask: "",
        writing: undefined,
      });
    } catch (error) {
      if (pageOf(projectId).writing === run) keep(projectId, { writing: undefined, problem: messageOf(error) });
    }
  }

  function stopRun(projectId: string, run: string) {
    props.store.stopWritingIssue(projectId, run).catch((error: unknown) => keep(projectId, { problem: messageOf(error) }));
  }

  function stop() {
    const projectId = props.project.id;
    const run = page().writing;
    if (run === undefined) return;
    keep(projectId, { writing: undefined });
    stopRun(projectId, run);
  }

  function forget(projectId: string) {
    const run = pageOf(projectId).writing;
    setPages(({ [projectId]: _, ...rest }) => rest);
    if (run !== undefined) stopRun(projectId, run);
  }

  async function create() {
    const projectId = props.project.id;
    setCreating(true);
    keep(projectId, { problem: undefined });
    try {
      const { title, body, labels, assignees } = form();
      const link = await props.store.createIssue({ project_id: projectId, title: title.trim(), body, labels, assignees });
      forget(projectId);
      props.onCreated(link);
    } catch (error) {
      keep(projectId, { problem: messageOf(error) });
    } finally {
      setCreating(false);
    }
  }

  return (
    <div class="gh-scroll">
      <div class="gh-in">
        <Crumb kind="issue" project={props.project.name} onBack={props.onBack} />
        <h2 class="gh-item-title gh-form-title">New issue</h2>
        <div class="gh-form">
          <div class="gh-ask">
            <div class="gh-ask-row">
              <textarea
                aria-label="Describe the problem"
                placeholder="Describe the problem; Claude writes the issue"
                rows={2}
                value={page().ask}
                readOnly={writing()}
                onInput={(event) => keep(props.project.id, { ask: event.currentTarget.value })}
                onKeyDown={(event) => {
                  if (event.key === "Enter" && event.ctrlKey) {
                    event.preventDefault();
                    void write();
                  }
                }}
              />
              {/* One button for both, so focus stays on it when Write turns into Stop and back. */}
              <button
                type="button"
                class="gh-pill"
                classList={{ "gh-primary": !writing() }}
                aria-label={writing() ? "Stop writing" : undefined}
                disabled={!writing() && (page().ask.trim() === "" || creating())}
                onClick={() => (writing() ? stop() : void write())}
              >
                <Show when={!writing()}>
                  <ClaudeMark size={16} />
                </Show>
                {writing() ? "Stop" : "Write"}
              </button>
            </div>
            <p class="gh-ask-hint" aria-live="polite">
              <ClaudeMark size={16} />
              {writing()
                ? "Claude is writing the issue…"
                : "Claude reads the project if it needs to. Nothing is posted until you press Create issue."}
            </p>
          </div>
          <div class="gh-or">or write it yourself</div>
          <label>
            <span class="gh-field-label">Title</span>
            <input class="gh-input" value={form().title} onInput={(event) => change({ title: event.currentTarget.value })} />
          </label>
          <div>
            <span class="gh-field-label">Description</span>
            <MarkdownField label="Description" tall value={form().body} onInput={(body) => change({ body })} />
          </div>
          <div class="gh-pickers">
            <Picker
              name="Labels"
              one="label"
              all={meta()?.labels ?? []}
              picked={form().labels}
              onChange={(labels) => change({ labels })}
            />
            <Picker
              name="Assignees"
              one="assignee"
              all={(meta()?.assignees ?? []).map((name) => ({ name }))}
              picked={form().assignees}
              onChange={(assignees) => change({ assignees })}
            />
          </div>
          <div class="gh-foot">
            <Show when={page().problem}>
              {(message) => (
                <span class="gh-error" role="alert">
                  {message()}
                </span>
              )}
            </Show>
            <button
              type="button"
              class="gh-pill gh-ghost"
              onClick={() => {
                forget(props.project.id);
                props.onBack();
              }}
            >
              Cancel
            </button>
            <button
              type="button"
              class="gh-pill gh-primary"
              disabled={form().title.trim() === "" || creating() || writing()}
              onClick={() => void create()}
            >
              {creating() ? "Creating…" : "Create issue"}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
