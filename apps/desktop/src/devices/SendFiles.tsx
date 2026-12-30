import { createEffect, createMemo, createSignal, createUniqueId, For, on, onCleanup, Show } from "solid-js";
import { ChatIcon } from "../chat/icons";
import { count } from "../flows/losses";
import { shownSize } from "../picker/listing";
import { pick } from "../picker/request";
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
import { amountWords, canCancel, fileWords, filesWords, isUpToDate, megabytes, onTheWay, partOf, settledWords, staysWords } from "./words";
import "../picker/FilePicker.css";
import "./devices.css";

/** Projects compared at the same time: each has git and the other device at work. */
const AT_ONCE = 3;

/** Only what cannot replace anything newer goes along unasked. */
const goesAlong = ({ state }: LocalFile) => state === "new" || state === "newer";

/** What a project has here that the device lacks, a line each, and any other files last. */
export function SendFiles(props: { device: Device; projects: Project[]; state: DevicesState; canPick: boolean }) {
  /** Whether all were compared once: until then no line shows, as each new one would move the rest. */
  const [ready, setReady] = createSignal(false);
  const [found, setFound] = createSignal<Record<string, LocalFiles>>({});
  /** The files whose tick the owner has turned, each as it was when they did (`keyOf`). */
  const [turned, setTurned] = createSignal<ReadonlySet<string>>(new Set());
  const [open, setOpen] = createSignal<ReadonlySet<string>>(new Set());
  const { problem, run: act } = createAsk();
  const [opening, setOpening] = createSignal(false);
  const latest = new Map<string, number>();
  let gone = false;
  onCleanup(() => (gone = true));
  const id = () => props.device.id;

  async function compare(projectId: string) {
    const mine = (latest.get(projectId) ?? 0) + 1;
    latest.set(projectId, mine);
    const nothing = { files: [], folders: [], left_out: [] };
    const asked = props.state.localFiles(id(), projectId);
    const files = await asked.catch((error: unknown): LocalFiles => ({ ...nothing, problem: messageOf(error) }));
    if (!gone && latest.get(projectId) === mine) setFound((all) => ({ ...all, [projectId]: files }));
  }
  const met = new Set<string>();
  async function compareAll(left: string[]) {
    for (const one of left) met.add(one);
    const next = async () => {
      for (let one = left.shift(); one !== undefined && !gone; one = left.shift()) await compare(one);
    };
    await Promise.all(Array.from({ length: AT_ONCE }, next));
    setReady(true);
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
  const sendProject = (project: Project, files: LocalFile[]) =>
    act(async () => {
      const going = files.map(({ path, there }) => (there === undefined ? { path } : { path, replaces: there }));
      await send({ type: "project", project_id: project.id }, going);
    });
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

  const comparing = () => props.projects.filter((project) => found()[project.id] === undefined).length;
  const settled = () => props.projects.filter((project) => found()[project.id] !== undefined && isUpToDate(found()[project.id]!));
  const shown = () => props.projects.filter((project) => ready() && found()[project.id] !== undefined && !settled().includes(project));
  const rest = () => {
    if (comparing() > 0) return `Comparing ${count(comparing(), "project")}…`;
    return settled().length === 0 ? "" : `${count(settled().length, "project")} up to date`;
  };

  return (
    <div class="device-send" role="group" aria-label={`Send files to ${props.device.name}`}>
      <For each={shown()}>
        {(project) => {
          const listId = createUniqueId();
          const local = () => found()[project.id];
          const files = () => local()?.files ?? [];
          const ticked = createMemo(() => files().filter((file) => isTicked(project, file)));
          const isOpen = () => open().has(project.id);
          return (
            <Show
              when={files().length > 0}
              fallback={
                <>
                  <div class="send-row ui-row">
                    <span class="send-name ui-cut ui-grow" data-truncate>
                      {project.name}
                    </span>
                    <span class="send-about ui-cut" data-truncate>
                      {settledWords(local()!)}
                    </span>
                    <Show when={local()?.missing_project}>
                      <Button
                        kind="ghost"
                        size="sm"
                        label={`Send ${project.name} there`}
                        expanded={isOpen()}
                        disabled={onTheWay(props.device.files)}
                        onClick={() => setOpen((all) => flip(all, project.id))}
                      >
                        Send it there…
                      </Button>
                    </Show>
                  </div>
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
              <div class="send-row ui-row">
                <button
                  type="button"
                  class="send-open ui-row ui-grow"
                  aria-expanded={isOpen()}
                  aria-controls={listId}
                  onClick={() => setOpen((all) => flip(all, project.id))}
                >
                  <Icon name="forward" />
                  <span class="send-name ui-cut ui-grow" data-truncate>
                    {project.name}
                  </span>
                  <span class="send-about ui-cut">
                    {amountWords(ticked(), files().filter((file) => !isTicked(project, file)))}
                  </span>
                </button>
                <Button
                  size="sm"
                  label={`Send ${project.name}'s files`}
                  disabled={ticked().length === 0 || onTheWay(props.device.files)}
                  onClick={() => void sendProject(project, ticked())}
                >
                  Send
                </Button>
              </div>
              <Show when={isOpen()}>
                <div id={listId} class="send-files">
                  <For each={files()}>
                    {(file) => {
                      const on = () => isTicked(project, file);
                      return (
                        <button
                          type="button"
                          class="send-file ui-row"
                          role="checkbox"
                          aria-checked={on()}
                          onClick={() => setTurned((all) => flip(all, keyOf(project, file)))}
                        >
                          <span class="disk-tick ui-center" data-on={on() ? "" : undefined}>
                            <ChatIcon name="check" />
                          </span>
                          <span class="ui-cut ui-grow" data-truncate>
                            {file.path}
                          </span>
                          <span class="send-state" data-warn={goesAlong(file) ? undefined : ""}>
                            {fileWords(file, on())}
                          </span>
                          <span class="send-size">{shownSize(file.bytes)}</span>
                        </button>
                      );
                    }}
                  </For>
                  <For each={staysWords(local()!)}>{(line) => <p class="send-stays">{line}</p>}</For>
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
