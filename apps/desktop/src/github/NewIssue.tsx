import { createSignal, For, onCleanup, onMount, Show } from "solid-js";
import { base64Length, FILES_MB, IMAGE_TYPES, MAX_FILES, readFile } from "../chat/attachments";
import { ClaudeMark } from "../chat/ClaudeMark";
import type { DraftImage } from "../chat/draftImages";
import { FileChip } from "../chat/FileChip";
import { ImageCard } from "../chat/ImageCard";
import { Menu, type Point } from "../flows/Menu";
import type { GithubLink } from "../protocol/GithubLink";
import type { Project } from "../protocol/Project";
import { messageOf } from "../state/app";
import { GhIcon } from "./icons";
import { CATEGORY_LABELS, PRIORITIES, RARE } from "./lists";
import { isKeptHere } from "./localIssues";
import { MarkdownField } from "./MarkdownField";
import { Crumb, labelColor } from "./parts";
import type { GithubStore } from "./store";

type Form = { title: string; body: string; labels: string[]; assignees: string[] };
type Page = {
  form: Form;
  /** The words and files for Claude. */
  ask: string;
  files: DraftImage[];
  /** The name of Claude's run while it writes. */
  writing?: string;
  /** The issue is on its way to GitHub. */
  creating?: boolean;
  /** What the form said before that run, for when it ends without an issue. */
  before?: Pick<Form, "title" | "body">;
  /** An answer of Claude's landed. */
  answered?: boolean;
  /** The last thing that failed. */
  problem?: string;
  /** The issue the new one goes under. */
  parent?: GithubLink;
  /** An issue that was created but is not under its parent yet, and why when that failed. */
  loose?: { issue: GithubLink; parent: GithubLink; problem?: string };
};

/** What Claude gives an issue even in a project that has no such label. */
const GIVEN = [...CATEGORY_LABELS, ...PRIORITIES, RARE];
const EMPTY: Page = { form: { title: "", body: "", labels: [], assignees: [] }, ask: "", files: [] };

// Each project's page stays until the window closes, so leaving it loses nothing and Claude's
// answer still lands when it comes while the owner is elsewhere.
const [pages, setPages] = createSignal<Readonly<Record<string, Page>>>({});

const TOO_LARGE = `That is too large to send: the files for one issue must stay under ${FILES_MB} MB in all.`;
const UNREADABLE = "That could not be read. A folder cannot be pasted, only the files in it.";

const pageOf = (projectId: string) => pages()[projectId] ?? EMPTY;
const keep = (projectId: string, part: Partial<Page>) =>
  setPages((all) => ({ ...all, [projectId]: { ...(all[projectId] ?? EMPTY), ...part } }));

/** The project's page is for an issue under `parent` from now on, with whatever is written on it already. */
export const writeSubIssue = (projectId: string, parent: GithubLink) => keep(projectId, { parent });

/** A page left before anything was written on it is for an issue of its own again. */
export function dropEmptySubIssue(projectId: string) {
  const { form, ask, files, writing } = pageOf(projectId);
  if (form.title === "" && form.body === "" && ask === "" && files.length === 0 && writing === undefined) keep(projectId, { parent: undefined });
}

/** Ends the writing without an issue: the form is again as it was before Claude began one. */
function unwrite(projectId: string, part: Partial<Page> = {}) {
  const { form, before } = pageOf(projectId);
  keep(projectId, { ...part, form: { ...form, ...before }, writing: undefined, before: undefined });
}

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
  const page = () => pageOf(props.project.id);
  const form = () => page().form;
  const writing = () => page().writing !== undefined;
  const creating = () => page().creating === true;
  const meta = () => props.store.meta(props.project.id)?.value;
  onMount(() => props.store.loadMeta(props.project.id));

  const change = (part: Partial<Form>) => keep(props.project.id, { form: { ...form(), ...part } });

  const canWrite = () => (page().ask.trim() !== "" || page().files.length > 0) && !writing() && !creating();
  /** The project's labels, and once Claude gave a category and a priority also those it lacks, so another can be picked. */
  const labels = () => {
    const own = meta()?.labels ?? [];
    if (!page().answered) return own;
    return [...own, ...GIVEN.filter((name) => !own.some((label) => label.name === name)).map((name) => ({ name }))];
  };

  async function addFiles(pasted: File[]) {
    const projectId = props.project.id;
    try {
      const read = await Promise.all(pasted.map(readFile));
      const files = [...pageOf(projectId).files, ...read];
      if (files.reduce((sum, file) => sum + file.data_base64.length, 0) > MAX_FILES) throw new Error(TOO_LARGE);
      keep(projectId, { files, problem: undefined });
    } catch (error) {
      keep(projectId, { problem: error instanceof DOMException ? UNREADABLE : messageOf(error) });
    }
  }

  function onPaste(event: ClipboardEvent) {
    const pasted = [...(event.clipboardData?.files ?? [])];
    if (pasted.length === 0) return;
    event.preventDefault();
    if (writing()) return;
    // Read only once it is known to fit: a video would fill the window's memory first.
    if (pasted.reduce((sum, file) => sum + base64Length(file.size), 0) > MAX_FILES) keep(props.project.id, { problem: TOO_LARGE });
    else void addFiles(pasted);
  }

  async function write() {
    const projectId = props.project.id;
    const text = page().ask.trim();
    const files = page().files;
    if (!canWrite()) return;
    const run = crypto.randomUUID();
    const { title, body } = form();
    keep(projectId, { writing: run, before: { title, body }, problem: undefined });
    try {
      const written = await props.store.writeIssue(
        projectId,
        run,
        text,
        files.map(({ name, data_base64 }) => ({ name, data_base64 })),
        (soFar) => {
          if (pageOf(projectId).writing === run) keep(projectId, { form: { ...pageOf(projectId).form, ...soFar } });
        },
      );
      if (pageOf(projectId).writing !== run) return;
      const known = props.store.meta(projectId)?.value?.labels.map((label) => label.name);
      const labels = known === undefined ? written.labels : written.labels.filter((name) => known.includes(name) || GIVEN.includes(name));
      keep(projectId, {
        form: { ...pageOf(projectId).form, title: written.title, body: written.body, labels },
        ask: "",
        files: pageOf(projectId).files.filter((file) => !files.includes(file)),
        writing: undefined,
        before: undefined,
        answered: true,
      });
    } catch (error) {
      if (pageOf(projectId).writing === run) unwrite(projectId, { problem: messageOf(error) });
    }
  }

  function stopRun(projectId: string, run: string) {
    props.store.stopWritingIssue(projectId, run).catch((error: unknown) => keep(projectId, { problem: messageOf(error) }));
  }

  function stop() {
    const projectId = props.project.id;
    const run = page().writing;
    if (run === undefined) return;
    unwrite(projectId);
    stopRun(projectId, run);
  }

  function forget(projectId: string) {
    const run = pageOf(projectId).writing;
    const { loose, creating } = pageOf(projectId);
    setPages((all) => ({ ...all, [projectId]: { ...EMPTY, loose, creating } }));
    if (run !== undefined) stopRun(projectId, run);
  }

  let left = false;
  onCleanup(() => (left = true));
  /** Opens a new issue, unless the owner went on to something else while it was made. */
  function open(projectId: string, issue: GithubLink) {
    if (!left && props.project.id === projectId) props.onCreated(issue);
  }

  async function create() {
    const projectId = props.project.id;
    keep(projectId, { creating: true, problem: undefined });
    try {
      const sent = form();
      const { title, body, labels, assignees } = sent;
      const { parent } = page();
      const link = await props.store.createIssue({ project_id: projectId, title: title.trim(), body, labels, assignees });
      if (pageOf(projectId).form === sent) forget(projectId);
      if (parent === undefined) open(projectId, link);
      else await putUnder(projectId, link, parent);
    } catch (error) {
      keep(projectId, { problem: messageOf(error) });
    } finally {
      keep(projectId, { creating: false });
    }
  }

  /** The issue is there already, so only this step is made again when it fails. */
  async function putUnder(projectId: string, issue: GithubLink, parent: GithubLink) {
    keep(projectId, { loose: { issue, parent } });
    try {
      await props.store.change(projectId, "issue", parent.number, { type: "sub_issue", number: issue.number, on: true });
      keep(projectId, { loose: undefined });
      open(projectId, issue);
    } catch (error) {
      keep(projectId, { loose: { issue, parent, problem: messageOf(error) } });
    }
  }

  return (
    <div class="gh-scroll">
      <div class="gh-in">
        <Crumb kind="issue" project={props.project.name} onBack={props.onBack} />
        <h2 class="gh-item-title gh-form-title">{page().parent === undefined ? "New issue" : "New sub-issue"}</h2>
        <Show when={page().loose}>
          {(loose) => (
            <div class="gh-problem gh-loose" role={loose().problem === undefined ? "status" : "alert"}>
              <span>
                {loose().problem === undefined
                  ? `#${loose().issue.number} is created. Putting it under #${loose().parent.number}…`
                  : `#${loose().issue.number} is created, but it is not under #${loose().parent.number}: ${loose().problem}`}
              </span>
              <Show when={loose().problem !== undefined}>
                <button type="button" class="gh-pill" onClick={() => void putUnder(props.project.id, loose().issue, loose().parent)}>
                  Try again
                </button>
              </Show>
              <button
                type="button"
                class="gh-pill gh-ghost"
                onClick={() => {
                  const { issue } = loose();
                  keep(props.project.id, { loose: undefined });
                  props.onCreated(issue);
                }}
              >
                Open #{loose().issue.number}
              </button>
            </div>
          )}
        </Show>
        <Show when={page().parent}>
          {(parent) => (
            <p class="gh-parent">
              <GhIcon name="subs" />
              <span>
                Goes under #{parent().number} {parent().title}
              </span>
              <button
                type="button"
                class="gh-icon-button"
                aria-label="Make it an issue of its own"
                title="Make it an issue of its own"
                onClick={() => keep(props.project.id, { parent: undefined })}
              >
                <GhIcon name="cross" />
              </button>
            </p>
          )}
        </Show>
        <div class="gh-form">
          <div class="gh-ask">
            <Show when={page().files.length > 0}>
              <div class="gh-ask-files">
                <For each={page().files}>
                  {(file) => {
                    const remove = () => keep(props.project.id, { files: page().files.filter((f) => f !== file) });
                    return (
                      <Show
                        when={IMAGE_TYPES[file.media_type]}
                        fallback={<FileChip path={file.name} title={file.name} onRemove={writing() ? undefined : remove} />}
                      >
                        <ImageCard image={file} onRemove={writing() ? undefined : remove} />
                      </Show>
                    );
                  }}
                </For>
              </div>
            </Show>
            <div class="gh-ask-row">
              <textarea
                aria-label="Describe the problem"
                placeholder="Describe the problem, and paste pictures or files that show it; Claude writes the issue"
                rows={2}
                value={page().ask}
                readOnly={writing()}
                onInput={(event) => keep(props.project.id, { ask: event.currentTarget.value })}
                onPaste={onPaste}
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
                disabled={!writing() && !canWrite()}
                onClick={() => (writing() ? stop() : void write())}
              >
                <Show when={!writing()}>
                  <ClaudeMark size={16} />
                </Show>
                {writing() ? "Stop" : "Write"}
              </button>
            </div>
            {/* Always there, as a screen reader announces only what changes inside it. */}
            <p class="gh-ask-status" aria-live="polite">
              <Show when={writing()}>
                <ClaudeMark size={16} />
                Claude is writing the issue…
              </Show>
            </p>
          </div>
          <div class="gh-or">or write it yourself</div>
          <label>
            <span class="gh-field-label">Title</span>
            <input class="gh-input" value={form().title} readOnly={writing()} onInput={(event) => change({ title: event.currentTarget.value })} />
          </label>
          <div>
            <span class="gh-field-label">Description</span>
            <MarkdownField label="Description" tall value={form().body} readOnly={writing()} onInput={(body) => change({ body })} />
          </div>
          <div class="gh-pickers">
            <Picker
              name="Labels"
              one="label"
              all={labels()}
              picked={form().labels}
              onChange={(labels) => change({ labels })}
            />
            <Show when={!isKeptHere(props.project)}>
              <Picker
                name="Assignees"
                one="assignee"
                all={(meta()?.assignees ?? []).map((name) => ({ name }))}
                picked={form().assignees}
                onChange={(assignees) => change({ assignees })}
              />
            </Show>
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
