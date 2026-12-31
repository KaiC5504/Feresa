import {
  createEffect,
  createSignal,
  createUniqueId,
  For,
  type JSX,
  Match,
  on,
  onMount,
  Show,
  Switch,
} from "solid-js";
import { ChatIcon } from "../chat/icons";
import { ConfirmDialog } from "../flows/Dialog";
import type { Device } from "../protocol/Device";
import type { Devices } from "../protocol/Devices";
import type { PairConfirm } from "../protocol/PairConfirm";
import type { PairedPhone } from "../protocol/PairedPhone";
import type { Pairing } from "../protocol/Pairing";
import type { Project } from "../protocol/Project";
import { RemovePhone } from "../phone/RemovePhone";
import type { PhoneStore } from "../phone/store";
import { cannotNotify } from "../phone/trouble";
import { createAsk } from "../state/ask";
import { useNow, useSeconds } from "../state/clock";
import type { DevicesState } from "../state/devices";
import { Alert } from "../ui/Alert";
import { Button } from "../ui/Button";
import { Card } from "../ui/Card";
import { Each, idOf } from "../ui/Each";
import { Icon } from "../ui/Icon";
import { IconButton } from "../ui/IconButton";
import { StatusMark } from "../ui/StatusMark";
import { checkWord, createCheckUps } from "./checkUps";
import { MacDialog, PairedDialog, PhoneDialog, ThisDeviceDialog } from "./DeviceDialog";
import { DeviceDrawing, type Drawing, drawingOf } from "./DeviceDrawing";
import { DevicePoint } from "./DevicePoint";
import { type Doing, doing, minutesLeft } from "./words";
import "./devices.css";

/** `opened` for this device, which has no id while the link is closed. */
const HERE = "here";

/** `opened` for the Mac the simulators run on, and what its check goes by. */
const MAC = "mac";

/** Tiles in a row, so that they fill the page evenly. */
const columnsFor = (tiles: number) => (tiles < 4 ? tiles : tiles === 4 ? 2 : tiles < 7 ? 3 : 4);

type Step = "list" | "found" | "code" | "help";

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
  const { problem, run: act } = createAsk();
  const [help, setHelp] = createSignal(false);
  const [unpairing, setUnpairing] = createSignal<Device>();
  const [removing, setRemoving] = createSignal<PairedPhone>();
  let page!: HTMLElement;
  let title!: HTMLHeadingElement;
  const [opened, setOpened] = createSignal<string>();
  onMount(() => page.focus({ preventScroll: true }));
  props.phone.list();
  const checks = createCheckUps(props.state, () => props.devices);
  const now = useNow();
  const macOn = () => checks.of(MAC)?.reached === true;

  const phones = () => props.phone.status()?.phones ?? [];
  const phoneOn = (phone: { link: string }) => phone.link !== "away" && !props.phone.away();
  const openedDevice = () => props.devices.devices.find((device) => device.id === opened());
  const openedPhone = () => phones().find((phone) => phone.id === opened());
  // One that was unpaired must not open by itself when it is paired again.
  createEffect(() => {
    if (opened() !== HERE && opened() !== MAC && openedDevice() === undefined && openedPhone() === undefined) setOpened();
  });
  const close = () => setOpened();
  const alone = () => props.devices.devices.length === 0;
  const tiles = () => 1 + props.devices.devices.length + Math.max(1, phones().length) + (checks.hasMac() ? 1 : 0) + (alone() ? 1 : 0);

  const pairing = () => {
    const now = props.devices.pairing;
    return now?.failed === undefined ? now : undefined;
  };
  const step = (): Step => {
    if (pairing()?.confirm !== undefined) return "code";
    if (help()) return "help";
    if (pairing() !== undefined) return "found";
    return "list";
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
      case "list":
        return undefined;
      case "found":
        return pairing()!.found.length > 0
          ? "Pick the device to pair with."
          : "Press + on the other one's Devices page too.";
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
        removing(),
        opened(),
      ],
      () =>
        queueMicrotask(() => {
          if (document.activeElement !== document.body) return;
          (page.querySelector("h2") ?? title).focus({ preventScroll: true });
        }),
      { defer: true },
    ),
  );

  return (
    <section
      ref={page}
      class="devices-page"
      aria-label="Devices"
      tabindex="-1"
      onKeyDown={(event) => {
        if (event.key !== "Escape" || event.defaultPrevented || unpairing() !== undefined || removing() !== undefined) return;
        event.preventDefault();
        props.onLeave();
      }}
    >
      <div class="devices-head">
        <h1 ref={title} class="devices-title" tabindex="-1">
          Devices
        </h1>
        <Show when={step() === "list" && !alone()}>
          <IconButton label="Pair a device" icon="plus" onClick={() => void pair()} />
        </Show>
      </div>
      <Switch>
        <Match when={step() === "list"}>
          <Alert class="devices-trouble" text={trouble()} />
          <div class="devices-tiles" style={{ "--columns": columnsFor(tiles()) }}>
            <Tile
              name={props.devices.name}
              drawing={drawingOf(props.devices.kind, props.devices.name)}
              on
              says={checkWord(checks.of(HERE), true) === undefined ? "This device" : undefined}
              check={checkWord(checks.of(HERE), true)}
              onOpen={() => setOpened(HERE)}
            />
            <Each of={props.devices.devices} key={idOf}>
              {(device) => (
                <Tile
                  name={device().name}
                  drawing={drawingOf(device().kind, device().name)}
                  on={device().online}
                  doing={doing(device().online, device().files, device().update)}
                  check={checkWord(checks.of(device().id), device().online, now())}
                  onOpen={() => setOpened(device().id)}
                />
              )}
            </Each>
            <Show when={checks.hasMac()}>
              <Tile
                name="Mac"
                drawing="mac_mini"
                on={macOn()}
                check={checkWord(checks.of(MAC), macOn(), now())}
                onOpen={() => setOpened(MAC)}
              />
            </Show>
            <Show
              when={phones().length > 0}
              fallback={
                <Tile
                  name="iPhone"
                  drawing="phone"
                  on={false}
                  says={props.phone.status() === undefined ? "" : "Set up"}
                  onOpen={() => props.onPhone()}
                />
              }
            >
              <Each of={phones()} key={idOf}>
                {(phone) => (
                  <Tile
                    name={phone().name}
                    drawing="phone"
                    on={phoneOn(phone())}
                    doing={doing(phoneOn(phone()), phone().files)}
                    warning={props.phone.away() ? undefined : cannotNotify(phone().notify_trouble)}
                    onOpen={() => setOpened(phone().id)}
                  />
                )}
              </Each>
            </Show>
            <Show when={alone()}>
              <button type="button" class="device-tile device-tile-new" aria-label="Pair a device" onClick={() => void pair()}>
                <span class="device-plus ui-center">
                  <Icon name="plus" />
                </span>
                <span class="device-caption">
                  <span class="device-name">Pair a device</span>
                  <span class="device-sub">{props.devices.linked ? "" : "Until then, nothing is open on your network"}</span>
                </span>
              </button>
            </Show>
          </div>
        </Match>
        <Match when={true}>
          <div class="devices-column ui-stack">
            <p role="status">{said()}</p>
            <Switch>
              <Match when={step() === "found" && pairing()}>
                {(now) => (
                  <FoundCard
                    pairing={now()}
                    onPick={(id) => void act(() => props.state.pick(id))}
                    onHelp={() => setHelp(true)}
                    onCancel={() => void stop()}
                  />
                )}
              </Match>
              <Match when={pairing()?.confirm}>
                {(confirm) => <CodeCard confirm={confirm()} onAnswer={(same) => void act(() => props.state.confirm(same))} />}
              </Match>
              <Match when={step() === "help"}>
                <HelpCard addresses={props.devices.addresses} onConnect={(address) => act(() => props.state.connect(address))} />
              </Match>
            </Switch>
            <Alert class="devices-trouble" text={trouble()} />
            <Show when={step() === "help"}>
              <div class="devices-buttons">
                <Button onClick={() => void stop()}>Cancel</Button>
                <Button kind="primary" onClick={() => void pair()}>
                  Look again
                </Button>
              </div>
            </Show>
          </div>
        </Match>
      </Switch>
      <Show when={opened() === HERE}>
        <ThisDeviceDialog
          devices={props.devices}
          state={props.state}
          canPick={props.canPick}
          checked={checks.of(HERE)}
          onCheck={() => void checks.check({ type: "here" })}
          onClose={close}
        />
      </Show>
      <Show when={opened() === MAC && checks.of(MAC)}>
        {(checked) => (
          <MacDialog on={macOn()} checked={checked()} onCheck={() => void checks.check({ type: "mac" })} onClose={close} />
        )}
      </Show>
      <Show when={unpairing() === undefined && openedDevice()}>
        {(device) => (
          <PairedDialog
            device={device()}
            projects={props.projects}
            state={props.state}
            canPick={props.canPick}
            checked={checks.of(device().id)}
            onCheck={() => void checks.checkPaired(device().id)}
            onUnpair={() => setUnpairing(device())}
            onClose={close}
          />
        )}
      </Show>
      <Show when={removing() === undefined && openedPhone()}>
        {(phone) => (
          <PhoneDialog
            phone={phone()}
            store={props.phone}
            canPick={props.canPick}
            onOpen={() => props.onPhone()}
            onRemove={() => setRemoving(phone())}
            onClose={close}
          />
        )}
      </Show>
      <Show when={removing()} keyed>
        {(phone) => <RemovePhone phone={phone} store={props.phone} onClose={() => setRemoving()} />}
      </Show>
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

/** One device: its drawing, its name, and `says` or else whether it is on and what it is doing, `warning`, or how its check went. */
function Tile(props: {
  name: string;
  drawing: Drawing;
  on: boolean;
  says?: string;
  doing?: Doing;
  warning?: string;
  check?: { text: string; warn?: boolean };
  onOpen(): void;
}) {
  const warning = () => {
    if (props.doing !== undefined) return undefined;
    return props.warning ?? (props.check?.warn ? props.check.text : undefined);
  };
  return (
    <button type="button" class="device-tile" data-off={props.on ? undefined : ""} onClick={() => props.onOpen()}>
      <DeviceDrawing drawing={props.drawing} on={props.on} />
      <span class="device-caption">
        <span class="device-name ui-cut" data-truncate>
          {props.name}
        </span>
        <span class="device-sub ui-row" data-failed={props.doing?.failed ? "" : undefined} data-warn={warning() && ""}>
          <Show when={props.says === undefined} fallback={props.says}>
            <DevicePoint on={props.on} word={props.doing?.text ?? warning() ?? props.check?.text} />
          </Show>
        </span>
        <span class="device-progress">
          <Show when={props.doing?.part !== undefined}>
            <i style={{ width: `${props.doing!.part}%` }} />
          </Show>
        </span>
      </span>
    </button>
  );
}

const DeviceCard = (props: { children: JSX.Element }) => (
  <Card flush>
    <div class="devices-list">{props.children}</div>
  </Card>
);

const Row = (props: { mark: JSX.Element; name?: string; sub: string; children: JSX.Element }) => (
  <div class="device-row ui-row">
    {props.mark}
    <div class="ui-stack ui-grow">
      <Show when={props.name}>
        <span class="device-name ui-cut" data-truncate>
          {props.name}
        </span>
      </Show>
      <span class="device-sub">{props.sub}</span>
    </div>
    <div class="device-acts">{props.children}</div>
  </div>
);

function FoundCard(props: { pairing: Pairing; onPick(deviceId: string): void; onHelp(): void; onCancel(): void }) {
  const now = useSeconds(() => true);
  return (
    <DeviceCard>
      <Each of={props.pairing.found} key={idOf}>
        {(device) => (
          <Row mark={<Icon name="devices" />} name={device().name} sub="Wants to pair">
            <Button size="sm" onClick={() => props.onPick(device().id)}>
              Pair
            </Button>
          </Row>
        )}
      </Each>
      <Row
        mark={<StatusMark status="running" label="Looking" />}
        sub={`Looking for ${props.pairing.found.length > 0 ? "more" : "the other device"}, ${minutesLeft(props.pairing.until_ms, now())} left`}
      >
        <Button kind="ghost" size="sm" onClick={props.onHelp}>
          Not showing up?
        </Button>
        <Button kind="ghost" size="sm" onClick={props.onCancel}>
          Cancel
        </Button>
      </Row>
    </DeviceCard>
  );
}

function CodeCard(props: { confirm: PairConfirm; onAnswer(same: boolean): void }) {
  return (
    <Card>
      <div class="code ui-stack">
        <h2 tabindex="-1">Does {props.confirm.device.name} show the same code?</h2>
        <div class="code-digits" role="img" aria-label={[...props.confirm.digits].join(" ")}>
          <For each={[...props.confirm.digits]}>{(digit) => <i class="ui-center">{digit}</i>}</For>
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
  const { busy, run } = createAsk();
  const addressId = createUniqueId();
  const connect = () => {
    if (address().trim() !== "" && !busy()) void run(() => props.onConnect(address().trim()));
  };
  return (
    <Card>
      <div class="pair-help ui-stack">
        <h2 tabindex="-1">The other device is not showing up</h2>
        <ul class="ui-list">
          <li>
            <Icon name="devices" />
            <span>
              Press <b>+</b> on the other one's Devices page too, within two minutes.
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
              onKeyDown={(event) => event.key === "Enter" && connect()}
            />
            <Button disabled={busy() || address().trim() === ""} onClick={connect}>
              Connect
            </Button>
          </div>
        </div>
      </div>
    </Card>
  );
}
