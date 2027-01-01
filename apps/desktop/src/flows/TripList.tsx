import { createEffect, createMemo, createSignal, Match, on, onCleanup, Show, Switch } from "solid-js";
import type { Connection } from "../client/connection";
import type { LandingChanged } from "../protocol/LandingChanged";
import type { Trip } from "../protocol/Trip";
import type { SessionStatus } from "../protocol/SessionStatus";
import type { TripFixState } from "../protocol/TripFixState";
import type { TripKind } from "../protocol/TripKind";
import { createAsk } from "../state/ask";
import { Alert } from "../ui/Alert";
import { Button } from "../ui/Button";
import { Each, idOf } from "../ui/Each";
import { IconButton } from "../ui/IconButton";
import { StatusMark } from "../ui/StatusMark";
import "./TripList.css";

/** A device whose Claudes' failures are listed. */
export type TripPlace = {
  id: string;
  /** Absent for this one. */
  name?: string;
  conn: Connection;
};

type Row = Trip & { place: TripPlace; trip: Trip };

const SHOWN = 3;
const SAY_INSTALLED_MS = 900;

const SETTLES_MS = 150;

const MARKS: Record<Exclude<TripFixState, "did_not_hold">, { mark: SessionStatus; says: string }> = {
  working: { mark: "running", says: "Claude is fixing this" },
  needs_you: { mark: "needs_you", says: "Claude needs you" },
  stopped: { mark: "failed", says: "Stopped before it was fixed" },
  // Marked as a turn that ended and was not seen.
  fixed: { mark: "idle", says: "Fixed" },
};

const FAILS: Record<TripKind, string> = {
  python_library: "is not installed",
  node_package: "is not installed",
  program: "is not installed",
  path: "is not there",
  not_bash: "does not work in Bash",
  not_powershell: "does not work in PowerShell",
};

const day = (ms: number) => new Date(ms).toLocaleDateString("en-GB", { day: "numeric", month: "short" });
const counted = (count: number, one: string) => `${count} ${one}${count === 1 ? "" : "s"}`;

const waits = ({ fix }: Row) => fix?.state === "needs_you" || fix?.state === "stopped";

/** What is known of the cause. */
function hint({ fix, found_in }: Row) {
  if (fix?.state === "fixed") return fix.done;
  if (fix?.state === "did_not_hold") return "The fix did not hold";
  if (found_in === undefined) return undefined;
  const places = found_in.map((folder) => folder || "the project's own folder");
  if (places.length === 0) return "Nowhere in the project";
  const last = places.pop();
  return places.length === 0 ? `It is in ${last}` : `It is in ${places.join(", ")} and ${last}`;
}

const numbers = ({ times, chats, since_ms }: Row) => `${counted(times, "time")} in ${counted(chats, "chat")} · since ${day(since_ms)}`;

function about(row: Row) {
  const where = row.project && row.place.name && `On ${row.place.name}`;
  return [hint(row), where, row.fix?.state === "fixed" ? undefined : numbers(row)].filter(Boolean).join(" · ");
}

/** The few things the owner's Claudes fail on most, on all devices together, each with its fix. */
export function TripList(props: { places: TripPlace[]; onOpen(sessionId: string): void }) {
  const [found, setFound] = createSignal<ReadonlyMap<string, Trip[]>>(new Map());
  const [note, setNote] = createSignal<string>();
  /** Whether Feresa has them fixed by itself, by device; one from before it could has none. */
  const [byItself, setByItself] = createSignal<ReadonlyMap<string, boolean>>(new Map());
  const switching = createAsk();
  let left = false;
  onCleanup(() => (left = true));

  async function load(place: TripPlace) {
    // One that is away, or has a Feresa from before the list, has nothing to show.
    const [trips, auto] = await Promise.all([
      place.conn.request("trips.list", {}).catch(() => []),
      place.conn.request("trips.by_itself", {}).catch(() => undefined),
    ]);
    if (left) return;
    setFound((now) => new Map(now).set(place.id, trips));
    if (auto !== undefined) setByItself((now) => new Map(now).set(place.id, auto.on));
  }

  /** Reads a device's list anew when it says so, or when a session that fixes something goes on or ends. */
  function follow(place: TripPlace) {
    let due: ReturnType<typeof setTimeout> | undefined;
    const soon = () => {
      clearTimeout(due);
      due = setTimeout(() => void load(place), SETTLES_MS);
    };
    const fixes = (id: string) => found().get(place.id)?.some((trip) => trip.fix?.session_id === id) && soon();
    const landings = new Map<string, string>();
    /** A command that prints says so each second, which changes nothing here. */
    const lands = ({ session_id, now }: LandingChanged) => {
      const { run, ...rest } = now ?? {};
      const step = JSON.stringify([rest, run?.started_ms, run?.done]);
      if (landings.get(session_id) === step) return;
      landings.set(session_id, step);
      soon();
    };
    const stops = [
      place.conn.on("trips.changed", soon),
      place.conn.on("session.changed", ({ id }) => fixes(id)),
      place.conn.on("session.removed", ({ session_id }) => fixes(session_id)),
      place.conn.on("landing.changed", lands),
    ];
    onCleanup(() => {
      clearTimeout(due);
      stops.forEach((stop) => stop());
    });
    void load(place);
  }
  const reached = createMemo(() => props.places.map((place) => place.id).join(" "));
  createEffect(on(reached, () => props.places.forEach(follow)));

  const able = () => props.places.filter((place) => byItself().has(place.id));
  // One that is on uses tokens, so the switch says so, and turns it off.
  const anyByItself = () => able().some((place) => byItself().get(place.id));
  const flip = () =>
    switching.run(async () => {
      const to = !anyByItself();
      await Promise.all(able().map((place) => place.conn.request("trips.set_by_itself", { on: to })));
      setByItself(new Map(able().map((place) => [place.id, to])));
    });

  /** The rows that install something, or say why that failed: they stay until the owner is done with them. */
  const [held, setHeld] = createSignal<ReadonlySet<string>>(new Set());
  const hold = (id: string, on: boolean) =>
    setHeld((now) => {
      if (now.has(id) === on) return now;
      const next = new Set(now);
      if (on) next.add(id);
      else next.delete(id);
      return next;
    });

  const rows = createMemo(() => {
    const all = props.places
      .flatMap((place) => (found().get(place.id) ?? []).map((trip): Row => ({ ...trip, id: `${place.id} ${trip.id}`, place, trip })))
      // One that waits for the owner keeps Feresa from the others, so it is always seen.
      .sort((a, b) => Number(waits(b)) - Number(waits(a)) || b.times - a.times);
    const fixed = all.filter((row) => row.fix?.state === "fixed");
    const open = all.filter((row) => row.fix?.state !== "fixed");
    const kept = held();
    // What was just fixed has a row, however much is left.
    let free = (fixed.length > 0 ? SHOWN - 1 : SHOWN) - open.filter((row) => kept.has(row.id)).length;
    const shown = open.filter((row) => kept.has(row.id) || free-- > 0);
    return [...shown, ...fixed.slice(0, Math.max(SHOWN - shown.length, 0))];
  });

  function TripRow(own: { row: Row }) {
    const ask = createAsk();
    const [installed, setInstalled] = createSignal(false);
    const { place, trip } = own.row;
    const params = { trip_id: trip.id };
    const { id } = own.row;
    createEffect(() => hold(id, ask.busy() || ask.problem() !== undefined));
    onCleanup(() => hold(id, false));
    const install = () =>
      ask.run(async () => {
        const { after_restart } = await place.conn.request("trips.install", params);
        setInstalled(true);
        if (after_restart) setNote(`${trip.name} is installed. Chats find it once ${place.name ?? "this PC"} has restarted.`);
        await new Promise((done) => setTimeout(done, SAY_INSTALLED_MS));
        await load(place);
      });
    const fix = () =>
      ask.run(async () => {
        await place.conn.request("trips.fix", params);
        await load(place);
      });
    const standing = () => {
      const state = own.row.fix?.state;
      return state === undefined || state === "did_not_hold" ? undefined : MARKS[state];
    };
    const underWay = () => own.row.fix?.state === "working" || own.row.fix?.state === "needs_you";
    const clear = () =>
      ask.run(async () => {
        await place.conn.request("trips.clear", params);
        await load(place);
      });
    const plain = () => own.row.kind === "python_library" || own.row.kind === "node_package";
    return (
      <li class="trip ui-row" classList={{ "trip-held": held().has(id) }}>
        <div class="trip-of">
          <span class="trip-tag ui-cut" classList={{ "trip-tag-device": own.row.project === undefined }} title={own.row.project ?? place.name}>
            {own.row.project ?? place.name ?? "This PC"}
          </span>
        </div>
        <div class="ui-grow">
          <p class="trip-name ui-cut">
            <Show when={plain()} fallback={<code>{own.row.name}</code>}>
              {own.row.name}
            </Show>{" "}
            {FAILS[own.row.kind]}
          </p>
          <p class="trip-about ui-cut" title={about(own.row)}>
            {about(own.row)}
          </p>
          <Alert class="trip-problem" text={ask.problem()} />
        </div>
        <Switch
          fallback={
            <Show when={byItself().has(place.id)}>
              <Button kind="primary" size="sm" label={`Let Claude fix ${own.row.name}`} disabled={ask.busy()} onClick={() => void fix()}>
                {ask.busy() ? "Starting…" : "Let Claude fix it"}
              </Button>
            </Show>
          }
        >
          <Match when={standing()}>
            {(now) => (
              <>
                <span class="trip-now ui-inline" role="status">
                  <span class="ui-inline" aria-hidden="true">
                    <StatusMark status={now().mark} unread={now().mark === "idle"} />
                  </span>
                  {now().says}
                </span>
                <Show when={own.row.fix?.session_id}>
                  {(session) => (
                    <Button kind="ghost" size="sm" label={`Open the session that fixes ${own.row.name}`} onClick={() => props.onOpen(session())}>
                      Open
                    </Button>
                  )}
                </Show>
              </>
            )}
          </Match>
          <Match when={own.row.install}>
            {(command) => (
              <span title={command()}>
                <Button kind="primary" size="sm" label={`Install ${own.row.name}`} disabled={ask.busy()} onClick={() => void install()}>
                  {installed() ? "Installed" : ask.busy() ? "Installing…" : "Install"}
                </Button>
              </span>
            )}
          </Match>
        </Switch>
        <Show when={!underWay()}>
          <IconButton icon="close" class="trip-clear" label={`Take ${own.row.name} off the list`} title="Take off the list" disabled={ask.busy()} onClick={() => void clear()} />
        </Show>
      </li>
    );
  }

  return (
    <div class="trips-place">
      <Show when={rows().length > 0 || note() || anyByItself()}>
        <section class="trips card card-flush" aria-label="Claude keeps failing on">
          <div class="trips-head ui-row">
            <h2 class="trips-title ui-grow">{rows().length > 0 ? "Claude keeps failing on" : "Nothing Claude keeps failing on"}</h2>
            <Show when={able().length > 0}>
              <button
                type="button"
                class="trips-switch ui-inline"
                role="switch"
                aria-checked={anyByItself()}
                title="Feresa starts one session at a time, once for each, and installs what it knows. This uses tokens without a click."
                disabled={switching.busy()}
                onClick={() => void flip()}
              >
                Fix these by itself
              </button>
            </Show>
          </div>
          <Alert class="trips-note trip-problem" text={switching.problem()} />
          <Show when={rows().length > 0}>
            <ul class="ui-list">
              <Each of={rows()} key={idOf}>
                {(row) => <TripRow row={row()} />}
              </Each>
            </ul>
          </Show>
          <Show when={note()}>{(said) => <p class="trips-note" role="status">{said()}</p>}</Show>
        </section>
      </Show>
    </div>
  );
}
