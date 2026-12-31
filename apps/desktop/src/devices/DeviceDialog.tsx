import { createSignal, createUniqueId, type JSX, Show } from "solid-js";
import { Modal } from "../flows/Modal";
import { pick } from "../picker/request";
import type { PhoneStore } from "../phone/store";
import { isAboutKey, whyNot } from "../phone/trouble";
import type { Device } from "../protocol/Device";
import type { Devices } from "../protocol/Devices";
import type { DeviceUpdate } from "../protocol/DeviceUpdate";
import type { PairedPhone } from "../protocol/PairedPhone";
import type { Project } from "../protocol/Project";
import { messageOf } from "../state/app";
import { useNow } from "../state/clock";
import type { DevicesState } from "../state/devices";
import { Alert } from "../ui/Alert";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";
import { IconButton } from "../ui/IconButton";
import { CheckList } from "./CheckList";
import type { Checked } from "./checkUps";
import { DeviceDrawing, type Drawing, drawingOf } from "./DeviceDrawing";
import { DevicePoint } from "./DevicePoint";
import { FilesLine, SendFiles, SentBar } from "./SendFiles";
import { dayAndTime, onTheWay, updateWords } from "./words";
import "../flows/flows.css";
import "./devices.css";

/** The box a device opens: its drawing and name, what `children` say of it, and what can be done to it. */
function DeviceBox(props: {
  name: string;
  drawing: Drawing;
  on: boolean;
  sub: JSX.Element;
  builtMs?: number;
  onRename?(name: string): Promise<void>;
  actions?: JSX.Element;
  onClose(): void;
  children?: JSX.Element;
}) {
  const titleId = createUniqueId();
  const now = useNow();
  const [name, setName] = createSignal<string>();
  const [problem, setProblem] = createSignal<string>();
  const renaming = () => name() !== undefined;
  let renameButton: HTMLButtonElement | undefined;

  function close() {
    setName();
    setProblem();
    queueMicrotask(() => renameButton?.focus());
  }
  async function save() {
    const next = name()?.trim() ?? "";
    if (next === "") return;
    if (next === props.name) return close();
    try {
      await props.onRename!(next);
      close();
    } catch (error) {
      setProblem(messageOf(error));
    }
  }

  return (
    <Modal class="dialog device-dialog" labelledBy={titleId} busy={false} onClose={() => (renaming() ? close() : props.onClose())}>
      <div class="device-head">
        <DeviceDrawing drawing={props.drawing} on={props.on} />
        <div class="ui-stack ui-grow">
          <h2 id={titleId} class="device-title ui-cut" classList={{ "sr-only": renaming() }} data-truncate>
            {props.name}
          </h2>
          <Show when={renaming()} fallback={<span class="device-sub ui-row">{props.sub}</span>}>
            <input
              ref={(field) =>
                queueMicrotask(() => {
                  field.focus();
                  field.select();
                })
              }
              class="dialog-input"
              aria-label="Name"
              maxlength={30}
              value={name()}
              onInput={(event) => setName(event.currentTarget.value)}
              onKeyDown={(event) => {
                if (event.key !== "Enter") return;
                event.preventDefault();
                void save();
              }}
            />
          </Show>
        </div>
        <Show when={!renaming()}>
          <IconButton label="Close" icon="close" unhinted onClick={() => props.onClose()} />
        </Show>
      </div>
      <Alert class="flow-error" text={problem()} />
      <div class="device-body">{props.children}</div>
      <div class="device-foot">
        <Show
          when={!renaming()}
          fallback={
            <>
              <Button kind="ghost" size="sm" disabled={name()?.trim() === ""} onClick={() => void save()}>
                Save
              </Button>
              <Button kind="ghost" size="sm" onClick={close}>
                Cancel
              </Button>
            </>
          }
        >
          <Show when={props.onRename}>
            <Button ref={(button) => (renameButton = button)} kind="ghost" size="sm" label={`Rename ${props.name}`} onClick={() => setName(props.name)}>
              Rename
            </Button>
          </Show>
          {props.actions}
        </Show>
        <Show when={props.builtMs}>{(built) => <span class="device-version">Version {dayAndTime(built(), now())}</span>}</Show>
      </div>
    </Modal>
  );
}

/** What a box needs of its device's check. */
interface Checks {
  checked?: Checked;
  onCheck(): void;
}

const CheckAgain = (props: Checks) => (
  <Button kind="ghost" size="sm" disabled={props.checked?.busy !== false} onClick={() => props.onCheck()}>
    {props.checked?.busy === false ? "Check again" : "Checking"}
  </Button>
);

/** The Mac of the simulators, which no Feresa runs on. */
export function MacDialog(props: Checks & { checked: Checked; on: boolean; onClose(): void }) {
  return (
    <DeviceBox
      name="Mac"
      drawing="mac_mini"
      on={props.on}
      sub={<DevicePoint on={props.on} more=" · over SSH" />}
      actions={<CheckAgain checked={props.checked} onCheck={props.onCheck} />}
      onClose={props.onClose}
    >
      <CheckList checked={props.checked} on={props.on} />
    </DeviceBox>
  );
}

export function ThisDeviceDialog(props: Checks & { devices: Devices; state: DevicesState; canPick: boolean; onClose(): void }) {
  return (
    <DeviceBox
      name={props.devices.name}
      drawing={drawingOf(props.devices.kind, props.devices.name)}
      on
      sub="This device"
      builtMs={props.devices.built_ms}
      onRename={(name) => props.state.rename(undefined, name)}
      actions={<CheckAgain checked={props.checked} onCheck={props.onCheck} />}
      onClose={props.onClose}
    >
      <Show when={props.checked}>{(checked) => <CheckList checked={checked()} on />}</Show>
      <Show when={props.devices.devices.length > 0 && props.devices.runs_folder}>
        {(folder) => <RunsFolder folder={folder()} canPick={props.canPick} onPick={props.state.setRunsFolder} />}
      </Show>
    </DeviceBox>
  );
}

export function PairedDialog(props: Checks & {
  device: Device;
  projects: Project[];
  state: DevicesState;
  canPick: boolean;
  onUnpair(): void;
  onClose(): void;
}) {
  const id = () => props.device.id;
  return (
    <DeviceBox
      name={props.device.name}
      drawing={drawingOf(props.device.kind, props.device.name)}
      on={props.device.online}
      sub={<LastSeen on={props.device.online} ms={props.device.last_seen_ms} />}
      builtMs={props.device.built_ms}
      onRename={(name) => props.state.rename(id(), name)}
      actions={
        <>
          <Button kind="ghost" size="sm" label={`Unpair ${props.device.name}`} onClick={() => props.onUnpair()}>
            Unpair
          </Button>
          <Show when={props.device.online}>
            <CheckAgain checked={props.checked} onCheck={props.onCheck} />
          </Show>
        </>
      }
      onClose={props.onClose}
    >
      <Show when={props.checked}>{(checked) => <CheckList checked={checked()} on={props.device.online} />}</Show>
      <Show when={props.device.update}>{(update) => <UpdateLine update={update()} />}</Show>
      <Show when={props.device.files}>
        {(files) => <FilesLine files={files()} name={props.device.name} onStop={() => props.state.stopFiles(id())} />}
      </Show>
      <Show when={props.device.online} fallback={<p class="device-quiet">Files can go once it is on.</p>}>
        <SendFiles device={props.device} projects={props.projects} state={props.state} canPick={props.canPick} />
      </Show>
    </DeviceBox>
  );
}

const NEARBY: Partial<Record<PairedPhone["link"], string>> = {
  same_network: " · same network",
  internet: " · over the internet",
  relay: " · through a relay",
};

export function PhoneDialog(props: {
  phone: PairedPhone;
  store: PhoneStore;
  canPick: boolean;
  onOpen(): void;
  onRemove(): void;
  onClose(): void;
}) {
  const [problem, setProblem] = createSignal<string>();
  const on = () => props.phone.link !== "away" && !props.store.away();
  const refusal = () => props.store.status()?.push_key?.problem;
  async function send() {
    const { id, name } = props.phone;
    setProblem();
    const paths = await pick("files", undefined, undefined, { to: name });
    if (paths.length === 0) return;
    await props.store.sendFiles(id, paths).catch((error: unknown) => setProblem(messageOf(error)));
  }
  return (
    <DeviceBox
      name={props.phone.name}
      drawing="phone"
      on={on()}
      sub={<LastSeen on={on()} ms={props.phone.last_seen_ms} pairedMs={props.phone.paired_ms} more={NEARBY[props.phone.link]} />}
      actions={
        <>
          <Button kind="ghost" size="sm" onClick={() => props.onOpen()}>
            Phone page
          </Button>
          <Button
            kind="ghost"
            size="sm"
            label={`Remove ${props.phone.name}`}
            disabled={props.store.away()}
            onClick={() => props.onRemove()}
          >
            Remove
          </Button>
        </>
      }
      onClose={props.onClose}
    >
      <Show when={!props.store.away() && props.phone.notify_trouble}>
        {(trouble) => (
          <div class="send-row ui-row">
            <span class="ui-grow device-trouble" data-warn={trouble() === "switched_off" ? undefined : ""}>
              {whyNot(trouble(), refusal())}
            </span>
            <Show when={isAboutKey(trouble())}>
              <Button size="sm" onClick={() => props.onOpen()}>
                Choose a key
              </Button>
            </Show>
          </div>
        )}
      </Show>
      <Show when={props.phone.files}>
        {(files) => <FilesLine files={files()} name={props.phone.name} onStop={() => props.store.stopFiles(props.phone.id)} />}
      </Show>
      <Show when={props.canPick}>
        <div class="send-row ui-row">
          <span class="ui-grow">Files</span>
          <Button
            size="sm"
            label={`Send files to ${props.phone.name}`}
            disabled={props.store.away() || onTheWay(props.phone.files)}
            onClick={() => void send()}
          >
            Choose…
          </Button>
        </div>
      </Show>
      <Alert class="send-problem" text={problem()} />
    </DeviceBox>
  );
}

function LastSeen(props: { on: boolean; ms?: number; pairedMs?: number; more?: string }) {
  const now = useNow();
  const more = () => {
    if (props.on) return props.more;
    if (props.ms !== undefined) return ` · last seen ${dayAndTime(props.ms, now())}`;
    return props.pairedMs === undefined ? undefined : ` · paired ${dayAndTime(props.pairedMs, now())}, not seen since`;
  };
  return <DevicePoint on={props.on} more={more()} />;
}

function UpdateLine(props: { update: DeviceUpdate }) {
  const now = useNow();
  return (
    <div class="device-update" data-failed={props.update.state.type === "failed" ? "" : undefined}>
      <SentBar state={props.update.state} />
      <span>{updateWords(props.update, now())}</span>
    </div>
  );
}

/** Where the commands of the other devices run on this one. */
function RunsFolder(props: { folder: string; canPick: boolean; onPick(folder: string): Promise<void> }) {
  const [problem, setProblem] = createSignal<string>();
  const [busy, setBusy] = createSignal(false);
  async function change() {
    setProblem();
    const [folder] = await pick("folder", { title: "Folder for other devices' commands", action: "Use this folder" });
    if (folder === undefined) return;
    setBusy(true);
    await props.onPick(folder).catch((error: unknown) => setProblem(messageOf(error)));
    setBusy(false);
  }
  return (
    <>
      <div class="send-row ui-row">
        <div class="ui-grow">
          <span>Commands from other devices</span>
          <p class="device-runs">{props.folder}</p>
        </div>
        <Show when={props.canPick}>
          <Button size="sm" label="Change the folder for other devices' commands" disabled={busy()} onClick={() => void change()}>
            {busy() ? "Changing" : "Change"}
          </Button>
        </Show>
      </div>
      <Alert class="send-problem" text={problem()} />
    </>
  );
}
