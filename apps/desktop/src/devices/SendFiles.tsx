import { batch, createEffect, createMemo, createSignal, createUniqueId, For, on, onCleanup, Show } from "solid-js";
import { ChatIcon } from "../chat/icons";
import { count } from "../flows/losses";
import { shownSize } from "../picker/listing";
import { pick } from "../picker/request";
import type { DefaultBranches } from "../protocol/DefaultBranches";
import type { Device } from "../protocol/Device";
import type { DeviceUpdateState } from "../protocol/DeviceUpdateState";
import type { FilesGoTo } from "../protocol/FilesGoTo";
import type { FilesSent } from "../protocol/FilesSent";
import type { FilesSentState } from "../protocol/FilesSentState";
import type { FileToSend } from "../protocol/FileToSend";
import type { LocalFile } from "../protocol/LocalFile";
import type { LocalFiles } from "../protocol/LocalFiles";
import type { MissingProject } from "../protocol/MissingProject";
import type { Project } from "../protocol/Project";
import { messageOf } from "../state/app";
import { createAsk } from "../state/ask";
import { useNow } from "../state/clock";
import { withMember } from "../state/collections";
import type { DevicesState } from "../state/devices";
import { Alert } from "../ui/Alert";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";
import { foldersDisk } from "./foldersDisk";
import {
  canCancel,
  canUpdate,
  fileWords,
  filesWords,
  isAtOdds,
  isHeld,
  isTold,
  isUpToDate,
  megabytes,
  onTheWay,
  partOf,
  projectWords,
  saysMore,
  staysWords,
} from "./words";
import "../picker/FilePicker.css";
import "./devices.css";

/** Projects whose files are compared at the same time, and as many branches: each has git and the other device at work. */
const AT_ONCE = 6;

/** How long a project waits for GitHub once its files were compared. */
const LONGEST_HOLD_MS = 3000;

/** How wide the bars are that stand for what is still to come, in %. */
const BARS = [44, 62, 30, 50, 36];

/** Only what cannot replace anything newer and holds no secret goes along unasked. */
const goesAlong = ({ state, key }: LocalFile) => key === undefined && (state === "new" || state === "newer");

async function each(left: string[], work: (one: string) => Promise<void>) {
  const next = async () => {
    for (let one = left.shift(); one !== undefined; one = left.shift()) await work(one);
  };
  await Promise.all(Array.from({ length: AT_ONCE }, next));
}

/** How each project stands against the device's, a row each, and any other files last. */
export function SendFiles(props: { device: Device; projects: Project[]; state: DevicesState; canPick: boolean }) {
  const id = () => props.device.id;
  const last = [...props.state.lastCompared(id())];
  const [found, setFound] = createSignal<Record<string, LocalFiles>>(
    Object.fromEntries(last.map(([project, { files }]) => [project, files])),
  );
  /** How each project's default branch stands, or why that is not known. */
  const [branches, setBranches] = createSignal<Record<string, DefaultBranches | string>>(
    Object.fromEntries(last.flatMap(([project, { branches }]) => (branches === undefined ? [] : [[project, branches]]))),
  );
  /** What has been answered since the box opened, as `files <project>` and `branch <project>`. */
  const [answered, setAnswered] = createSignal<ReadonlySet<string>>(new Set());
  /** The projects that have waited long enough for GitHub. */
  const [late, setLate] = createSignal<ReadonlySet<string>>(new Set());
  const [updating, setUpdating] = createSignal<ReadonlySet<string>>(new Set());
  /** The files whose tick the owner has turned, each as it was when they did (`keyOf`). */
  const [turned, setTurned] = createSignal<ReadonlySet<string>>(new Set());
  const [open, setOpen] = createSignal<ReadonlySet<string>>(new Set());
  const { problem, run: act } = createAsk();
  const [opening, setOpening] = createSignal(false);
  /** The keys being compared for the first time, as `project|path`. */
  const [picking, setPicking] = createSignal<ReadonlySet<string>>(new Set());
  const asking = new Map<string, Promise<void>>();
  let gone = false;
  onCleanup(() => (gone = true));
  const isMissing = (project: string) => found()[project]?.missing_project !== undefined;
  const hasAnswered = (what: "files" | "branch", project: string) => answered().has(`${what} ${project}`);

  /** One after the other, so an older answer never lands on a newer one. */
  function inTurn(what: string, ask: () => Promise<void>) {
    const mine = (asking.get(what) ?? Promise.resolve()).then(ask);
    asking.set(what, mine.catch(() => {}));
    return mine;
  }
  /** Keeps what was found for the next time the box opens. A failure never takes the place of an answer. */
  function keep(project: string) {
    const [files, now] = [found()[project], branches()[project]];
    const known = props.state.lastCompared(id());
    const before = known.get(project);
    if (files === undefined || (files.problem !== undefined && before !== undefined && before.files.problem === undefined)) return;
    known.set(project, { files, branches: isTold(before?.branches) && now !== undefined && !isTold(now) ? before!.branches : now });
  }
  const compare = (projectId: string, picked?: string) =>
    inTurn(`files ${projectId}`, async () => {
      const nothing = { files: [], folders: [], left_out: [], only_there: [] };
      const asked = props.state.localFiles(id(), projectId, picked);
      const files = await asked.catch((error: unknown): LocalFiles => ({ ...nothing, problem: messageOf(error) }));
      if (gone) return;
      const wasMissing = isMissing(projectId);
      batch(() => {
        setFound((all) => ({ ...all, [projectId]: files }));
        if (files.missing_project !== undefined) {
          setBranches(({ [projectId]: _, ...all }) => all);
          setAnswered((all) => withMember(all, `branch ${projectId}`, false));
        }
        setAnswered((all) => withMember(all, `files ${projectId}`, true));
      });
      keep(projectId);
      if (wasMissing && !isMissing(projectId)) void askBranch(projectId);
    });
  const askBranch = (projectId: string, update = false) =>
    inTurn(`branch ${projectId}`, async () => {
      const asked = props.state.defaultBranch(id(), projectId, update);
      const now = update ? await asked : await asked.catch(messageOf);
      // Of a project that is not there only that is told.
      if (gone || isMissing(projectId)) return;
      batch(() => {
        setBranches((all) => ({ ...all, [projectId]: now }));
        setAnswered((all) => withMember(all, `branch ${projectId}`, true));
      });
      keep(projectId);
    });
  const met = new Set<string>();
  async function compareAll(all: string[]) {
    if (all.length === 0) return;
    for (const one of all) met.add(one);
    // Only an update that was tried knows some of the reasons to stay behind, so those are kept.
    const isKept = (one: string) => hasAnswered("branch", one) && isHeld(branches()[one]);
    const askable = all.filter((one) => !isMissing(one) && !isKept(one));
    const files = each([...all], async (one) => {
      if (gone) return;
      await compare(one);
      // GitHub can be slow, and no file waits long for it.
      setTimeout(() => gone || setLate((late) => withMember(late, one, true)), LONGEST_HOLD_MS);
    });
    const branch = each(askable, async (one) => {
      if (!gone) await askBranch(one);
    });
    await Promise.all([files, branch]);
  }
  const ids = () => props.projects.map((project) => project.id);
  createEffect(on(ids, (all) => void compareAll(all.filter((one) => !met.has(one)))));
  createEffect(
    on(
      () => props.device.files?.state.type,
      // A project that failed near its end can be there all the same.
      (now) => (now === "done" || (now === "failed" && props.device.files?.whole_project)) && void compareAll(ids()),
      { defer: true },
    ),
  );

  const flip = (all: ReadonlySet<string>, one: string) => withMember(all, one, !all.has(one));
  // With what is there, so agreeing to replace one version says nothing of the next.
  const keyOf = (project: Project, file: LocalFile) => `${project.id}|${file.path}|${file.there ?? ""}`;
  const isTicked = (project: Project, file: LocalFile) => goesAlong(file) !== turned().has(keyOf(project, file));

  const send = (to: FilesGoTo, files: FileToSend[]) => props.state.sendFiles({ device_id: id(), to, files });
  const sendProject = async (project: Project, files: LocalFile[]) => {
    const going = files.map(({ path, there }) => (there === undefined ? { path } : { path, replaces: there }));
    await send({ type: "project", project_id: project.id }, going);
    const keys = files.filter((file) => file.key !== undefined).map((file) => keyOf(project, file));
    setTurned((all) => new Set([...all].filter((one) => !keys.includes(one))));
  };
  /** Brings the default branch up to date where it is behind, and sends the files. */
  const bringUp = (project: Project, files: LocalFile[]) =>
    act(async () => {
      setUpdating((all) => withMember(all, project.id, true));
      try {
        if (hasAnswered("branch", project.id) && canUpdate(branches()[project.id])) await askBranch(project.id, true);
        if (files.length > 0) await sendProject(project, files);
        else await compare(project.id);
      } finally {
        setUpdating((all) => withMember(all, project.id, false));
      }
    });
  /** A key is compared before it can be sent, so the owner sees what it would replace. */
  async function pickKey(project: Project, path: string) {
    const key = `${project.id}|${path}`;
    setPicking((all) => withMember(all, key, true));
    await compare(project.id, path);
    setPicking((all) => withMember(all, key, false));
    const now = found()[project.id]?.files.find((file) => file.path === path);
    if (now !== undefined && now.state !== "not_compared") setTurned((all) => withMember(all, keyOf(project, now), true));
  }
  const sendWhole = (project: Project, folder: string) =>
    act(async () => {
      await props.state.sendProject({ device_id: id(), project_id: project.id, folder });
      setOpen((all) => new Set([...all].filter((one) => one !== project.id)));
    });
  const sendOthers = () =>
    act(async () => {
      const [device, name] = [id(), props.device.name];
      const folders = (path?: string) => props.state.folders(device, path);
      setOpening(true);
      const first = await folders().finally(() => setOpening(false));
      if (gone) return;
      const [folder, setFolder] = createSignal(first.path);
      const paths = await pick("files", undefined, undefined, { to: name, into: { disk: foldersDisk(folders), folder, setFolder } });
      if (paths.length > 0) await send({ type: "folder", path: folder() }, paths.map((path) => ({ path })));
    });

  /** Whether the row can say how the project stands, or stood when the box was last open. */
  const isKnown = ({ id }: Project) => {
    const local = found()[id];
    if (local === undefined) return false;
    return isMissing(id) || branches()[id] !== undefined || (late().has(id) && saysMore(local));
  };
  const isChecked = ({ id }: Project) => hasAnswered("files", id) && (isMissing(id) || hasAnswered("branch", id));
  /** Whether what the row offers goes by the files as they are now. */
  const isReady = (project: Project) => isChecked(project) || (hasAnswered("files", project.id) && late().has(project.id));
  const isSettled = (project: Project) => isKnown(project) && isUpToDate(found()[project.id]!, branches()[project.id]);
  const rest = () => {
    const checked = props.projects.filter(isChecked).length;
    if (checked < props.projects.length)
      return last.length > 0 && props.projects.every(isKnown) ? "Checking again…" : `Comparing, ${checked} of ${props.projects.length} done`;
    const settled = props.projects.filter(isSettled).length;
    return settled === 0 ? "" : `${count(settled, "project")} up to date`;
  };

  return (
    <div class="device-send" role="group" aria-label={`Send files to ${props.device.name}`}>
      <For each={props.projects}>
        {(project, at) => {
          const listId = createUniqueId();
          /** Whether the row was there before its words, which then come in softly. */
          const waited = isKnown(project) ? undefined : "";
          const local = () => (isKnown(project) ? found()[project.id] : undefined);
          const files = () => local()?.files ?? [];
          const ticked = createMemo(() => files().filter((file) => isTicked(project, file)));
          const isOpen = () => open().has(project.id);
          const words = createMemo(() => {
            const known = local();
            return known && projectWords(known, ticked(), branches()[project.id], props.device.name, isChecked(project));
          });
          const About = () => (
            <Show
              when={words()}
              fallback={
                <span class="send-bar" role="img" aria-label="Comparing" style={{ width: `${BARS[at() % BARS.length]}%` }}>
                  <i />
                </span>
              }
            >
              {(said) => <span class="send-about">{said().about}</span>}
            </Show>
          );
          const isAnswered = () => hasAnswered("branch", project.id);
          /** With files to send, an old answer about the branch does not hold them back. */
          const behind = () =>
            isKnown(project) && canUpdate(branches()[project.id]) && (isAnswered() || !isReady(project) || ticked().length === 0);
          const isUpdating = () => updating().has(project.id);
          const Bring = () => (
            <Button
              size="sm"
              label={behind() ? `Update ${project.name}` : `Send ${project.name}'s files`}
              disabled={!isReady(project) || (behind() ? !isAnswered() : ticked().length === 0) || updating().size > 0 || onTheWay(props.device.files)}
              onClick={() => void bringUp(project, ticked())}
            >
              {isUpdating() ? "Updating…" : behind() ? "Update" : "Send"}
            </Button>
          );
          const Branch = () => (
            <For each={words()?.lines}>
              {(line) => (
                <p class="send-branch" data-waited={waited}>
                  {line}
                </p>
              )}
            </For>
          );
          return (
            <Show
              when={files().length + (local()?.only_there.length ?? 0) > 0}
              fallback={
                <>
                  <div class="send-row ui-row" data-waited={waited} data-quiet={isSettled(project) ? "" : undefined}>
                    <span class="send-head ui-stack ui-grow">
                      <span class="send-name ui-cut" data-truncate>
                        {project.name}
                      </span>
                      <About />
                    </span>
                    <Show when={behind()}>
                      <Bring />
                    </Show>
                    <Show when={local()?.missing_project}>
                      <Button
                        kind="ghost"
                        size="sm"
                        label={`Send ${project.name} there`}
                        expanded={isOpen()}
                        disabled={!isReady(project) || onTheWay(props.device.files)}
                        onClick={() => setOpen((all) => flip(all, project.id))}
                      >
                        Send it there…
                      </Button>
                    </Show>
                  </div>
                  <Branch />
                  <Show when={isOpen() && local()?.missing_project}>
                    {(missing) => (
                      <MissingOffer
                        name={project.name}
                        missing={missing()}
                        busy={onTheWay(props.device.files)}
                        onSend={(folder) => sendWhole(project, folder)}
                      />
                    )}
                  </Show>
                </>
              }
            >
              <div class="send-row ui-row" data-waited={waited}>
                <button
                  type="button"
                  class="send-open ui-row ui-grow"
                  aria-expanded={isOpen()}
                  aria-controls={listId}
                  onClick={() => setOpen((all) => flip(all, project.id))}
                >
                  <Icon name="forward" />
                  <span class="ui-stack ui-grow">
                    <span class="send-name ui-cut" data-truncate>
                      {project.name}
                    </span>
                    <About />
                  </span>
                </button>
                <Bring />
              </div>
              <Branch />
              <Show when={isOpen()}>
                <div id={listId} class="send-files">
                  <For each={files()}>
                    {(file) => {
                      const on = () => isTicked(project, file);
                      const isPicking = () => picking().has(`${project.id}|${file.path}`);
                      return (
                        <button
                          type="button"
                          class="send-file ui-row"
                          role="checkbox"
                          aria-checked={on()}
                          disabled={file.state === "refused" || isPicking()}
                          onClick={() =>
                            file.state === "not_compared"
                              ? void pickKey(project, file.path)
                              : setTurned((all) => flip(all, keyOf(project, file)))
                          }
                        >
                          <span class="disk-tick ui-center" data-on={on() ? "" : undefined}>
                            <ChatIcon name="check" />
                          </span>
                          <span class="ui-cut ui-grow" data-truncate>
                            {file.path}
                          </span>
                          <span class="send-state" data-warn={isAtOdds(file) ? "" : undefined}>
                            {isPicking() ? "Comparing…" : fileWords(file, on(), props.device.name)}
                          </span>
                          <span class="send-size">{shownSize(file.bytes)}</span>
                        </button>
                      );
                    }}
                  </For>
                  <For each={staysWords(local()!, props.device.name)}>{(line) => <p class="send-stays">{line}</p>}</For>
                </div>
              </Show>
            </Show>
          );
        }}
      </For>
      <p class="send-rest" role="status">
        {rest()}
      </p>
      <Show when={props.canPick}>
        <div class="send-row ui-row">
          <span class="send-name ui-cut ui-grow">Other files</span>
          <Button size="sm" label="Choose other files" disabled={opening() || onTheWay(props.device.files)} onClick={() => void sendOthers()}>
            {opening() ? "Opening…" : "Choose…"}
          </Button>
        </div>
      </Show>
      <Alert class="send-problem" text={problem()} />
    </div>
  );
}

/** What sending a project the device does not have would take; nothing goes before the owner agrees. */
function MissingOffer(props: { name: string; missing: MissingProject; busy: boolean; onSend(folder: string): Promise<void> }) {
  const folderId = createUniqueId();
  const [typed, setTyped] = createSignal<string>();
  const [asking, setAsking] = createSignal(false);
  const folder = () => (typed() ?? props.missing.folder).trim();
  const off = () => props.busy || asking() || folder() === "";
  async function send() {
    if (off()) return;
    setAsking(true);
    await props.onSend(folder()).finally(() => setAsking(false));
  }
  return (
    <div class="send-offer">
      <label for={folderId}>{`${megabytes(Math.max(1, props.missing.bytes))} MB would go to`}</label>
      <div class="send-offer-line ui-row">
        <input
          id={folderId}
          class="dialog-input"
          value={typed() ?? props.missing.folder}
          disabled={asking()}
          spellcheck={false}
          onInput={(event) => setTyped(event.currentTarget.value)}
          onKeyDown={(event) => event.key === "Enter" && void send()}
        />
        <Button kind="primary" label={`Send ${props.name}`} disabled={off()} onClick={() => void send()}>
          Send project
        </Button>
      </div>
      <p>All its commits go along. Changes that are not committed stay here.</p>
    </div>
  );
}

export function SentBar(props: { state: DeviceUpdateState | FilesSentState }) {
  const part = () => partOf(props.state);
  return (
    <Show when={part() !== undefined}>
      <span class="device-update-bar" aria-hidden="true">
        <i style={{ width: `${part()}%` }} />
      </span>
    </Show>
  );
}

/** How the files on their way to a device go, or how the last ones went. */
export function FilesLine(props: { files: FilesSent; name: string; onStop(): Promise<void> }) {
  const now = useNow();
  const { problem, run } = createAsk();
  const state = () => props.files.state;
  const notes = () => {
    const at = state();
    return at.type === "done" ? at.notes : [];
  };
  return (
    <div class="device-files" data-failed={state().type === "failed" ? "" : undefined}>
      <SentBar state={state()} />
      <div class="device-files-line">
        {/* The count of bytes is not read out each time it moves. */}
        <span role="status" aria-live={state().type === "sending" ? "off" : "polite"}>
          {filesWords(props.files, props.name, now())}
        </span>
        <Show when={canCancel(props.files)}>
          <button type="button" onClick={() => void run(props.onStop)}>
            Cancel
          </button>
        </Show>
      </div>
      <For each={notes()}>{(note) => <p>{note}</p>}</For>
      <Show when={problem()}>{(text) => <p role="alert">{text()}</p>}</Show>
    </div>
  );
}
