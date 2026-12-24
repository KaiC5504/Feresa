import {
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  For,
  type JSX,
  Match,
  on,
  onCleanup,
  onMount,
  Show,
  Switch,
} from "solid-js";
import { ChatIcon } from "../chat/icons";
import { ConfirmDialog } from "../flows/Dialog";
import type { Device } from "../protocol/Device";
import type { DeviceKind } from "../protocol/DeviceKind";
import type { DeviceUpdate } from "../protocol/DeviceUpdate";
import type { Devices } from "../protocol/Devices";
import type { FoundDevice } from "../protocol/FoundDevice";
import type { PairConfirm } from "../protocol/PairConfirm";
import type { PairedPhone } from "../protocol/PairedPhone";
import type { Pairing } from "../protocol/Pairing";
import type { Project } from "../protocol/Project";
import type { PhoneStore } from "../phone/store";
import { pick } from "../picker/request";
import { messageOf } from "../state/app";
import { useNow } from "../state/clock";
import type { DevicesState } from "../state/devices";
import { Button } from "../ui/Button";
import { Card } from "../ui/Card";
import { Constellation } from "../ui/Constellation";
import { Icon } from "../ui/Icon";
import { StatusMark } from "../ui/StatusMark";
import { DevicePoint } from "./DevicePoint";
import { FilesLine, SendFiles } from "./SendFiles";
import { dayAndTime, minutesLeft, onTheWay, updateWords } from "./words";
import "./devices.css";

const PROMISE = "Move a session to another device and shut this PC down. The work carries on there.";

type Step = "none" | "list" | "found" | "code" | "help";

/** The devices sessions and files can go to, the iPhones, and pairing a new one. */
export function DevicesPage(props: {
  state: DevicesState;
  devices: Devices;
  projects: Project[];
  phone: PhoneStore;
  /** Whether files of this PC can be picked. */
  canPick: boolean;
  onPhone(): void;
  onLeave(): void;
}) {
  const [problem, setProblem] = createSignal<string>();
  const [help, setHelp] = createSignal(false);
  const [unpairing, setUnpairing] = createSignal<Device>();
  let page!: HTMLElement;
  let title!: HTMLHeadingElement;
  const [sendingTo, setSendingTo] = createSignal<string>();
  onMount(() => page.focus({ preventScroll: true }));
  props.phone.list();

  const pairing = () => {
    const now = props.devices.pairing;
    return now?.failed === undefined ? now : undefined;
  };
  const step = (): Step => {
    if (pairing()?.confirm !== undefined) return "code";
    if (help()) return "help";
    if (pairing() !== undefined) return "found";
    return props.devices.devices.length === 0 ? "none" : "list";
  };

  // Two minutes that found nobody end in the help; one the owner ended does not.
  let stopped = false;
  createEffect(
    on(
      () => props.devices.pairing,
      (now, before) => {
        if (now === undefined) {
          const nobody = before?.failed === undefined && before?.confirm === undefined && before?.found.length === 0;
          if (nobody && !stopped) setHelp(true);
          stopped = false;
        } else if (now.confirm !== undefined || now.found.length > (before?.found.length ?? 0)) setHelp(false);
      },
    ),
  );

  async function act(run: () => Promise<void>) {
    setProblem();
    try {
      await run();
    } catch (error) {
      setProblem(messageOf(error));
    }
  }
  const pair = () => {
    setHelp(false);
    return act(props.state.startPairing);
  };
  const stop = () => {
    setHelp(false);
    if (props.devices.pairing === undefined) return Promise.resolve();
    stopped = true;
    return act(props.state.stopPairing);
  };

  const said = () => {
    switch (step()) {
      case "none":
        return PROMISE;
      case "list":
        return "Sessions and files can move between these.";
      case "found":
        return pairing()!.found.length > 0
          ? "Pick the device to pair with."
          : "Press Pair a device on the other one too.";
      case "code":
        return `Pairing with ${pairing()!.confirm!.device.name}`;
      case "help":
        return "Pairing a device";
    }
  };

  const trouble = () => problem() ?? props.devices.pairing?.failed;

  // A press often removes its own button, and with it the focus the page hears Escape through.
  createEffect(
    on(
      () => [
        step(),
        pairing()?.confirm?.confirmed_here,
        trouble(),
        unpairing(),
        props.devices.devices.map((device) => device.files?.state.type).join(),
      ],
      () =>
        queueMicrotask(() => {
          if (document.activeElement !== document.body) return;
          (page.querySelector("h2") ?? title).focus({ preventScroll: true });
        }),
      { defer: true },
    ),
  );

  const Trouble = () => (
    <Show when={trouble()}>
      {(text) => (
        <p class="devices-trouble" role="alert">
          {text()}
        </p>
      )}
    </Show>
  );
  const PairButton = () => (
    <Button kind="primary" onClick={() => void pair()}>
      <Icon name="plus" />
      Pair a device
    </Button>
  );

  return (
    <section
      ref={page}
      class="devices-page"
      aria-label="Devices"
      tabindex="-1"
      onKeyDown={(event) => {
        if (event.key !== "Escape" || event.defaultPrevented || unpairing() !== undefined) return;
        event.preventDefault();
        props.onLeave();
      }}
    >
      <div class="devices-column">
        <div class="devices-head">
          <Constellation
            class="devices-sky"
            width={420}
            height={56}
            points={[[14, 46], [48, 14], [92, 30], [328, 14], [368, 36], [408, 12]]}
            links={[[0, 1], [1, 2], [3, 4], [4, 5]]}
          />
          <h1 ref={title} class="devices-title" tabindex="-1">
            Devices
          </h1>
          <p role="status">{said()}</p>
        </div>
        <Switch>
          <Match when={step() === "none" || step() === "list"}>
            <DeviceCard>
              <DeviceRow
                name={props.devices.name}
                kind={props.devices.kind}
                on
                sub={<ThisDevice builtMs={props.devices.built_ms} />}
                onRename={(name) => props.state.rename(undefined, name)}
              />
              <Show when={props.devices.devices.length > 0 && props.devices.runs_folder}>
                {(folder) => <RunsFolder folder={folder()} canPick={props.canPick} onPick={props.state.setRunsFolder} />}
              </Show>
              <For each={props.devices.devices.map((d) => d.id)}>
                {(id) => {
                  const device = () => props.devices.devices.find((d) => d.id === id);
                  return (
                    <Show when={device()}>
                      {(d) => (
                        <>
                        <DeviceRow
                          name={d().name}
                          kind={d().kind}
                          on={d().online}
                          sub={<Reach device={d()} />}
                          update={d().update}
                          onRename={(name) => props.state.rename(id, name)}
                          onUnpair={() => setUnpairing(d())}
                          sending={{
                            open: sendingTo() === id,
                            onToggle: () => setSendingTo((now) => (now === id ? undefined : id)),
                          }}
                        />
                        <Show when={d().files}>
                          {(files) => <FilesLine files={files()} name={d().name} onStop={() => props.state.stopFiles(d().id)} />}
                        </Show>
                        <Show when={sendingTo() === id && d().online}>
                          <SendFiles device={d()} projects={props.projects} state={props.state} canPick={props.canPick} />
                        </Show>
                        </>
                      )}
                    </Show>
                  );
                }}
              </For>
              <PhoneRows store={props.phone} canPick={props.canPick} onOpen={() => props.onPhone()} />
            </DeviceCard>
            <div class="devices-end">
              <Trouble />
              <PairButton />
              <Show when={!props.devices.linked}>
                <p class="devices-quiet">Until you press Pair a device, Feresa opens nothing on your network.</p>
              </Show>
            </div>
          </Match>
          <Match when={step() === "found" && pairing()}>
            {(now) => (
              <>
                <FoundCard
                  pairing={now()}
                  onPick={(id) => void act(() => props.state.pick(id))}
                  onHelp={() => setHelp(true)}
                  onCancel={() => void stop()}
                />
                <div class="devices-end">
                  <Trouble />
                </div>
              </>
            )}
          </Match>
          <Match when={pairing()?.confirm}>
            {(confirm) => (
              <>
                <CodeCard confirm={confirm()} onAnswer={(same) => void act(() => props.state.confirm(same))} />
                <div class="devices-end">
                  <Trouble />
                </div>
              </>
            )}
          </Match>
          <Match when={step() === "help"}>
            <HelpCard addresses={props.devices.addresses} onConnect={(address) => act(() => props.state.connect(address))} />
            <div class="devices-end">
              <Trouble />
              <div class="devices-buttons">
                <Button onClick={() => void stop()}>Cancel</Button>
                <Button kind="primary" onClick={() => void pair()}>
                  Look again
                </Button>
              </div>
            </div>
          </Match>
        </Switch>
      </div>
      <Show when={unpairing()} keyed>
        {(device) => (
          <ConfirmDialog
            title={`Unpair ${device.name}?`}
            body="Sessions and files can no longer move between it and this PC. The ones already moved stay where they are."
            action="Unpair"
            onConfirm={() => props.state.unpair(device.id)}
            onClose={() => setUnpairing()}
          />
        )}
      </Show>
    </section>
  );
}

const DeviceCard = (props: { children: JSX.Element }) => (
  <Card flush>
    <div class="devices-list">{props.children}</div>
  </Card>
);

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
    <div class="device-files">
      <div class="device-files-line">
        <span class="device-runs" title={props.folder}>
          Commands from your other devices run in {props.folder}
        </span>
        <Show when={props.canPick}>
          <button type="button" aria-label="Change the folder for other devices' commands" disabled={busy()} onClick={() => void change()}>
            {busy() ? "Changing" : "Change"}
          </button>
        </Show>
      </div>
      <Show when={problem()}>{(text) => <p role="alert">{text()}</p>}</Show>
    </div>
  );
}

const versionOf = (builtMs: number | undefined, now: number) =>
  builtMs === undefined ? "" : ` · version of ${dayAndTime(builtMs, now)}`;

function ThisDevice(props: { builtMs: number | undefined }) {
  const now = useNow();
  return <span>This device{versionOf(props.builtMs, now())}</span>;
}

function Reach(props: { device: Device }) {
  const now = useNow();
  const more = () => {
    const { online, last_seen_ms, built_ms } = props.device;
    const seen = online || last_seen_ms === undefined ? "" : ` · last seen ${dayAndTime(last_seen_ms, now())}`;
    return seen + versionOf(built_ms, now());
  };
  return <DevicePoint on={props.device.online} more={more()} />;
}

function UpdateLine(props: { update: DeviceUpdate }) {
  const now = useNow();
  const part = () => {
    const { state } = props.update;
    if (state.type !== "sending") return undefined;
    return state.total === 0 ? 0 : (state.sent / state.total) * 100;
  };
  return (
    <div class="device-update" data-failed={props.update.state.type === "failed" ? "" : undefined}>
      <Show when={part() !== undefined}>
        <span class="device-update-bar" aria-hidden="true">
          <i style={{ width: `${part()}%` }} />
        </span>
      </Show>
      <span>{updateWords(props.update, now())}</span>
    </div>
  );
}

const NEARBY: Partial<Record<PairedPhone["link"], string>> = {
  same_network: " · same network",
  internet: " · over the internet",
  relay: " · through a relay",
};

/** The iPhones that read and answer this PC's agents, or the way to pair the first. */
function PhoneRows(props: { store: PhoneStore; canPick: boolean; onOpen(): void }) {
  const now = useNow();
  const [problem, setProblem] = createSignal<{ id: string; text: string }>();
  const phones = () => props.store.status()?.phones ?? [];
  const on = (phone: PairedPhone) => phone.link !== "away" && !props.store.away();
  const more = (phone: PairedPhone) => {
    if (on(phone)) return NEARBY[phone.link] ?? "";
    return phone.last_seen_ms === undefined ? "" : ` · last seen ${dayAndTime(phone.last_seen_ms, now())}`;
  };
  async function send({ id, name }: PairedPhone) {
    setProblem();
    const paths = await pick("files", undefined, undefined, { to: name });
    if (paths.length === 0) return;
    await props.store.sendFiles(id, paths).catch((error: unknown) => setProblem({ id, text: messageOf(error) }));
  }
  const Row = (row: { name: string; off?: boolean; sub: JSX.Element; action: string; children?: JSX.Element }) => (
    <div class="device-row" data-off={row.off ? "" : undefined}>
      <Icon name="phone" />
      <div class="device-who">
        <span class="device-name" data-truncate>
          {row.name}
        </span>
        <span class="device-sub">{row.sub}</span>
      </div>
      <div class="device-acts">
        {row.children}
        <Button kind="ghost" size="sm" label={`${row.action} ${row.name}`} onClick={() => props.onOpen()}>
          {row.action}
        </Button>
      </div>
    </div>
  );
  return (
    <Show
      when={phones().length > 0}
      fallback={
        <Row
          name="iPhone"
          off
          sub={<span>Reads and answers your agents</span>}
          action={props.store.status() === undefined ? "Open" : "Set up"}
        />
      }
    >
      <For each={phones().map((phone) => phone.id)}>
        {(id) => (
          <Show when={phones().find((phone) => phone.id === id)}>
            {(phone) => (
              <>
                <Row
                  name={phone().name}
                  off={!on(phone())}
                  sub={<DevicePoint on={on(phone())} more={more(phone())} />}
                  action="Open"
                >
                  <Show when={props.canPick}>
                    <Button
                      kind="ghost"
                      size="sm"
                      label={`Send files to ${phone().name}`}
                      disabled={props.store.away() || onTheWay(phone().files)}
                      onClick={() => void send(phone())}
                    >
                      Send files
                    </Button>
                  </Show>
                </Row>
                <Show when={phone().files}>
                  {(files) => <FilesLine files={files()} name={phone().name} onStop={() => props.store.stopFiles(id)} />}
                </Show>
                <Show when={problem()?.id === id}>
                  <p class="device-files" data-failed="" role="alert">
                    {problem()!.text}
                  </p>
                </Show>
              </>
            )}
          </Show>
        )}
      </For>
    </Show>
  );
}

function DeviceRow(props: {
  name: string;
  kind: DeviceKind;
  on: boolean;
  sub: JSX.Element;
  update?: DeviceUpdate;
  onRename(name: string): Promise<void>;
  /** This device has none: it is paired with nobody but itself. */
  onUnpair?(): void;
  sending?: { open: boolean; onToggle(): void };
}) {
  const [name, setName] = createSignal<string>();
  const [problem, setProblem] = createSignal<string>();
  let renameButton!: HTMLButtonElement;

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
      await props.onRename(next);
      close();
    } catch (error) {
      setProblem(messageOf(error));
    }
  }

  return (
    <div class="device-row" data-off={props.on ? undefined : ""}>
      <Icon name={props.kind} />
      <Show
        when={name() !== undefined}
        fallback={
          <>
            <div class="device-who">
              <span class="device-name" data-truncate>
                {props.name}
              </span>
              <span class="device-sub">{props.sub}</span>
              <Show when={props.update}>{(update) => <UpdateLine update={update()} />}</Show>
            </div>
            <div class="device-acts">
              <Show when={props.sending}>
                {(sending) => (
                  <button
                    type="button"
                    class="btn btn-ghost btn-sm"
                    aria-label={sending().open && props.on ? `Close the files for ${props.name}` : `Send files to ${props.name}`}
                    aria-expanded={sending().open && props.on}
                    disabled={!props.on}
                    onClick={() => sending().onToggle()}
                  >
                    {sending().open && props.on ? "Close" : "Send files"}
                  </button>
                )}
              </Show>
              <button
                ref={renameButton}
                type="button"
                class="btn btn-ghost btn-sm"
                aria-label={`Rename ${props.name}`}
                onClick={() => setName(props.name)}
              >
                Rename
              </button>
              <Show when={props.onUnpair}>
                {(unpair) => (
                  <button
                    type="button"
                    class="btn btn-ghost btn-sm"
                    aria-label={`Unpair ${props.name}`}
                    onClick={() => unpair()()}
                  >
                    Unpair
                  </button>
                )}
              </Show>
            </div>
          </>
        }
      >
        <div class="device-who">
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
              if (event.key === "Enter") void save();
              else if (event.key === "Escape") close();
              else return;
              event.preventDefault();
            }}
          />
          <Show when={problem()}>
            {(text) => (
              <p class="flow-error" role="alert">
                {text()}
              </p>
            )}
          </Show>
        </div>
        <div class="device-acts">
          <Button kind="ghost" size="sm" disabled={name()?.trim() === ""} onClick={() => void save()}>
            Save
          </Button>
          <Button kind="ghost" size="sm" onClick={close}>
            Cancel
          </Button>
        </div>
      </Show>
    </div>
  );
}

function FoundCard(props: { pairing: Pairing; onPick(deviceId: string): void; onHelp(): void; onCancel(): void }) {
  const [now, setNow] = createSignal(Date.now());
  const timer = setInterval(() => setNow(Date.now()), 1000);
  onCleanup(() => clearInterval(timer));
  return (
    <DeviceCard>
      {/* By id: the whole list comes anew each time, and a rebuilt row would drop the focus. */}
      <For each={props.pairing.found.map((d) => d.id)}>
        {(id) => {
          const device = createMemo<FoundDevice>((last) => props.pairing.found.find((d) => d.id === id) ?? last!);
          return (
            <div class="device-row">
              <Icon name="devices" />
              <div class="device-who">
                <span class="device-name" data-truncate>
                  {device().name}
                </span>
                <span class="device-sub">Wants to pair</span>
              </div>
              <div class="device-acts device-acts-tone">
                <Button size="sm" onClick={() => props.onPick(id)}>
                  Pair
                </Button>
              </div>
            </div>
          );
        }}
      </For>
      <div class="device-row">
        <StatusMark status="running" label="Looking" />
        <div class="device-who">
          <span class="device-sub">
            {`Looking for ${props.pairing.found.length > 0 ? "more" : "the other device"}, ${minutesLeft(props.pairing.until_ms, now())} left`}
          </span>
        </div>
        <div class="device-acts">
          <Button kind="ghost" size="sm" onClick={props.onHelp}>
            Not showing up?
          </Button>
          <Button kind="ghost" size="sm" onClick={props.onCancel}>
            Cancel
          </Button>
        </div>
      </div>
    </DeviceCard>
  );
}

function CodeCard(props: { confirm: PairConfirm; onAnswer(same: boolean): void }) {
  return (
    <Card>
      <div class="code">
        <h2 tabindex="-1">Does {props.confirm.device.name} show the same code?</h2>
        <div class="code-digits" role="img" aria-label={[...props.confirm.digits].join(" ")}>
          <For each={[...props.confirm.digits]}>{(digit) => <i>{digit}</i>}</For>
        </div>
        <div class="devices-buttons">
          <Show
            when={!props.confirm.confirmed_here}
            fallback={
              <Button kind="primary" disabled>
                Waiting for {props.confirm.device.name}…
              </Button>
            }
          >
            <Button onClick={() => props.onAnswer(false)}>Different</Button>
            <Button kind="primary" onClick={() => props.onAnswer(true)}>
              Same code
            </Button>
          </Show>
        </div>
      </div>
    </Card>
  );
}

function HelpCard(props: { addresses: string[]; onConnect(address: string): Promise<void> }) {
  const [address, setAddress] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const addressId = createUniqueId();
  async function connect() {
    if (address().trim() === "" || busy()) return;
    setBusy(true);
    await props.onConnect(address().trim());
    setBusy(false);
  }
  return (
    <Card>
      <div class="pair-help">
        <h2 tabindex="-1">The other device is not showing up</h2>
        <ul>
          <li>
            <Icon name="devices" />
            <span>
              Press <b>Pair a device</b> on the other one too, within two minutes.
            </span>
          </li>
          <li>
            <ChatIcon name="shield" />
            <span>
              Allow Feresa through <b>Windows Firewall</b> for private networks, on both.
            </span>
          </li>
          <li>
            <ChatIcon name="globe" />
            <span>
              Set the Wi-Fi to <b>Private</b> in Windows Settings, on both.
            </span>
          </li>
        </ul>
        <div>
          <label class="dialog-label" for={addressId}>
            Or type the address the other device shows.
            {props.addresses.length > 0 ? ` This one is ${props.addresses.join(" or ")}.` : ""}
          </label>
          <div class="pair-address">
            <input
              id={addressId}
              class="dialog-input"
              spellcheck={false}
              value={address()}
              onInput={(event) => setAddress(event.currentTarget.value)}
              onKeyDown={(event) => event.key === "Enter" && void connect()}
            />
            <Button disabled={busy() || address().trim() === ""} onClick={() => void connect()}>
              Connect
            </Button>
          </div>
        </div>
      </div>
    </Card>
  );
}
