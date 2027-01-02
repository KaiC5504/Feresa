import { createMemo, createSignal, createUniqueId, For, onMount, Show } from "solid-js";
import { KindIcon } from "../chat/FileChip";
import { ChatIcon } from "../chat/icons";
import type { AppInstall } from "../protocol/AppInstall";
import type { SetStartSettingsParams } from "../protocol/SetStartSettingsParams";
import type { SlashCommand } from "../protocol/SlashCommand";
import type { StartSettings } from "../protocol/StartSettings";
import { createAsk } from "../state/ask";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";
import { listen } from "../ui/listen";
import { Dialog } from "./Dialog";
import "./StartSettings.css";

/** How a project's sessions start: the skill for issues, and the files its new worktrees get; and what runs after a merge. */
export function StartSettingsDialog(props: {
  project: string;
  /** Off for a folder without git, whose sessions get no worktrees. */
  worktrees: boolean;
  settings: StartSettings;
  commands: SlashCommand[];
  /** Named from the project's folder, a folder with a slash after it. */
  pickFiles(): Promise<string[]>;
  onSave(settings: Omit<SetStartSettingsParams, "project_id">): Promise<void>;
  onClose(): void;
}) {
  const [skill, setSkill] = createSignal(props.settings.skill);
  const [files, setFiles] = createSignal(props.settings.files);
  const [afterMerge, setAfterMerge] = createSignal(props.settings.after_merge ?? "");
  const [about, setAbout] = createSignal(props.settings.after_merge_about ?? "");
  const [install, setInstall] = createSignal(props.settings.app_install?.command ?? "");
  const [paths, setPaths] = createSignal((props.settings.app_install?.paths ?? []).join("\n"));
  const { busy, problem, run } = createAsk({ done: () => props.onClose() });
  const skillId = createUniqueId();
  const filesId = createUniqueId();
  const afterId = createUniqueId();
  const aboutId = createUniqueId();
  const installId = createUniqueId();
  const pathsId = createUniqueId();
  const missing = () => skill() !== undefined && !props.commands.some((command) => command.name === skill());

  // Sent only when it was changed here: a card in a chat may have set another one meanwhile.
  const before = props.settings.after_merge ?? "";
  const aboutBefore = props.settings.after_merge_about ?? "";
  const appInstall = (): AppInstall => {
    const command = install().trim();
    return { command, paths: command === "" ? [] : pathsIn(paths()) };
  };
  const installBefore = JSON.stringify(appInstall());
  const isFound = () => props.settings.app_install_found === true && JSON.stringify(appInstall()) === installBefore;
  const save = () =>
    props.onSave({
      skill: skill(),
      files: files(),
      after_merge: afterMerge() === before ? undefined : afterMerge().trim(),
      after_merge_about: about() === aboutBefore ? undefined : about().trim(),
      app_install: JSON.stringify(appInstall()) === installBefore ? undefined : appInstall(),
    });

  async function add() {
    const picked = await props.pickFiles();
    setFiles((now) => [...now, ...picked.filter((file) => !now.includes(file))]);
  }

  return (
    <Dialog
      title={`Start settings for ${props.project}`}
      class="start-settings"
      error={problem()}
      busy={busy()}
      onClose={props.onClose}
      cancel="Cancel"
      actions={
        <Button kind="primary" disabled={busy()} onClick={() => void run(save)}>
          Save
        </Button>
      }
    >
      <h3 id={skillId} class="start-settings-label">
        Skill to start issues with
      </h3>
      <SkillField labelledBy={skillId} skill={skill()} commands={props.commands} onPick={setSkill} />
      <Show when={missing()}>
        <p class="start-settings-help">
          {props.commands.length === 0
            ? "Skills are listed once Claude has started in this project."
            : `Claude has not listed /${skill()} in this project. Until it does, messages start without it.`}
        </p>
      </Show>
      <Show when={props.worktrees}>
        <div class="start-settings-head ui-row">
          <h3 id={filesId} class="start-settings-label">
            Copy into new worktrees
          </h3>
          <Button kind="ghost" size="sm" disabled={busy()} onClick={() => void add()}>
            Add files
          </Button>
        </div>
        <ul class="start-settings-files ui-list" aria-labelledby={filesId}>
          <For each={files()} fallback={<li class="start-settings-none ui-row">Nothing is copied</li>}>
            {(file) => (
              <li class="ui-row">
                <Show when={file.endsWith("/")} fallback={<KindIcon path={file} />}>
                  <Icon name="folder" />
                </Show>
                <code class="ui-cut" title={file}>{file.replace(/\/$/, "")}</code>
                <button
                  type="button"
                  class="start-settings-remove ui-center"
                  aria-label={`Remove ${file.replace(/\/$/, "")}`}
                  disabled={busy()}
                  onClick={() => setFiles((now) => now.filter((other) => other !== file))}
                >
                  <Icon name="close" />
                </button>
              </li>
            )}
          </For>
        </ul>
        <p class="start-settings-help">
          Only what git does not track is copied, and a file the branch already has is never replaced.
        </p>
        <label for={afterId} class="start-settings-label start-settings-after">
          Run after a merge
        </label>
        <CodeField id={afterId} value={afterMerge()} disabled={busy()} onInput={setAfterMerge} />
        <p id={`${afterId}-help`} class="start-settings-help">
          In Git Bash in the project's folder, once a chat's finished work is on the main branch. Leave empty for nothing.
        </p>
        <Show when={afterMerge().trim() !== ""}>
          <label for={aboutId} class="start-settings-label start-settings-after">
            What it does
          </label>
          <input
            id={aboutId}
            class="start-settings-command start-settings-about"
            maxlength={80}
            autocomplete="off"
            placeholder="Builds the new version"
            aria-describedby={`${aboutId}-help`}
            disabled={busy()}
            value={about()}
            onInput={(event) => setAbout(event.currentTarget.value)}
          />
          <p id={`${aboutId}-help`} class="start-settings-help">
            The bar over the message box says this while it runs. Leave empty to see the command there.
          </p>
        </Show>
        <label for={installId} class="start-settings-label start-settings-after">
          Install the iPhone app after a merge
        </label>
        <CodeField id={installId} value={install()} disabled={busy()} onInput={setInstall} />
        <p id={`${installId}-help`} class="start-settings-help">
          <Show when={isFound()}>Found in scripts/mac.py. Clear it to turn the install off for good. </Show>
          In Git Bash in a fresh checkout of what was merged. Exit code 75 says the iPhone is away, and Feresa tries
          again. Leave empty for nothing.
        </p>
        <Show when={install().trim() !== ""}>
          <label for={pathsId} class="start-settings-label start-settings-after">
            What the app is built from
          </label>
          <CodeField id={pathsId} value={paths()} disabled={busy()} onInput={setPaths} />
          <p id={`${pathsId}-help`} class="start-settings-help">
            Files and folders from the project's folder, one on each line. The app is installed only when one of them
            changed. Leave empty for always.
          </p>
        </Show>
      </Show>
    </Dialog>
  );
}

const pathsIn = (text: string) => [
  ...new Set(
    text
      .split(/[,\n]/)
      .map((path) => path.trim().replace(/\\/g, "/"))
      .filter((path) => path !== ""),
  ),
];

/** Its help has the field's id with `-help` after it. */
function CodeField(props: { id: string; value: string; disabled: boolean; onInput(text: string): void }) {
  return (
    <textarea
      id={props.id}
      class="start-settings-command"
      rows={2}
      spellcheck={false}
      autocomplete="off"
      aria-describedby={`${props.id}-help`}
      disabled={props.disabled}
      value={props.value}
      onInput={(event) => props.onInput(event.currentTarget.value)}
    />
  );
}

function SkillField(props: {
  labelledBy: string;
  skill?: string;
  commands: SlashCommand[];
  onPick(skill: string | undefined): void;
}) {
  const [open, setOpen] = createSignal(false);
  const valueId = createUniqueId();
  let box!: HTMLDivElement;
  let field!: HTMLButtonElement;

  function close(refocus: boolean) {
    setOpen(false);
    if (refocus) field.focus();
  }

  listen(document, "pointerdown", (event) => {
    if (open() && !box.contains(event.target as Node)) close(false);
  }, true);

  return (
    <div ref={box} class="skill-pick">
      <button
        ref={field}
        type="button"
        class="skill-field ui-row"
        aria-haspopup="listbox"
        aria-expanded={open()}
        aria-labelledby={`${props.labelledBy} ${valueId}`}
        onClick={() => setOpen(!open())}
      >
        <span id={valueId} class="ui-cut">
          <Show when={props.skill} fallback="None">
            {(name) => <code>/{name()}</code>}
          </Show>
        </span>
        <ChatIcon name="chevron" />
      </button>
      <Show when={open()}>
        <SkillList
          labelledBy={props.labelledBy}
          skill={props.skill}
          commands={props.commands}
          onPick={(skill) => {
            props.onPick(skill);
            close(true);
          }}
          onClose={() => close(true)}
        />
      </Show>
    </div>
  );
}

function SkillList(props: {
  labelledBy: string;
  skill?: string;
  commands: SlashCommand[];
  onPick(skill: string | undefined): void;
  onClose(): void;
}) {
  const listId = createUniqueId();
  const [query, setQuery] = createSignal("");
  const rows = createMemo<{ name?: string; description: string }[]>(() => {
    const wanted = query().trim().replace(/^\//, "").toLowerCase();
    if (wanted === "") return [{ description: "The message starts with the issue" }, ...props.commands];
    const at = (command: SlashCommand) => command.name.toLowerCase().indexOf(wanted);
    // Those that start with it come first.
    return props.commands.filter((command) => at(command) >= 0).sort((a, b) => Number(at(a) > 0) - Number(at(b) > 0));
  });
  const [active, setActive] = createSignal(Math.max(0, rows().findIndex((row) => row.name === props.skill)));
  let list!: HTMLDivElement;
  let filter!: HTMLInputElement;

  const reveal = () => list.children[active()]?.scrollIntoView?.({ block: "nearest" });
  onMount(() => {
    filter.focus();
    reveal();
  });

  function onKeyDown(event: KeyboardEvent) {
    if (event.isComposing) return;
    const step = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
    const row = rows()[active()];
    if (step !== 0) {
      setActive(Math.max(0, Math.min(rows().length - 1, active() + step)));
      reveal();
    } else if (event.key === "Enter") {
      if (row !== undefined) props.onPick(row.name);
    } else if (event.key === "Escape" || event.key === "Tab") props.onClose();
    else return;
    event.preventDefault();
    event.stopPropagation();
  }

  return (
    <div class="skill-list">
      <label class="skill-filter ui-row">
        <ChatIcon name="search" />
        <input
          ref={filter}
          role="combobox"
          aria-label="Filter skills"
          aria-expanded="true"
          aria-controls={listId}
          aria-activedescendant={rows().length === 0 ? undefined : `${listId}-${active()}`}
          placeholder="Filter"
          spellcheck={false}
          onInput={(event) => {
            setQuery(event.currentTarget.value);
            setActive(0);
          }}
          onKeyDown={onKeyDown}
        />
      </label>
      <div ref={list} id={listId} class="skill-rows" role="listbox" aria-labelledby={props.labelledBy}>
        <For each={rows()} fallback={<p class="skill-none">Nothing matches</p>}>
          {(row, i) => (
            <div
              id={`${listId}-${i()}`}
              class="skill-row ui-row"
              role="option"
              aria-selected={row.name === props.skill}
              data-active={active() === i() ? "" : undefined}
              onMouseDown={(event) => event.preventDefault()}
              onClick={() => props.onPick(row.name)}
            >
              <Show when={row.name} fallback={<span>None</span>}>
                {(name) => <code>/{name()}</code>}
              </Show>
              <span class="skill-about ui-cut">{row.description}</span>
            </div>
          )}
        </For>
      </div>
    </div>
  );
}
