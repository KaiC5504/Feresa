import { createEffect, createMemo, createSignal, on, onCleanup, Show } from "solid-js";
import type { Connection } from "../client/connection";
import type { Trip } from "../protocol/Trip";
import type { TripKind } from "../protocol/TripKind";
import { createAsk } from "../state/ask";
import { Alert } from "../ui/Alert";
import { Button } from "../ui/Button";
import { Each, idOf } from "../ui/Each";
import { IconButton } from "../ui/IconButton";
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

const KINDS: Record<TripKind, string> = {
  python_library: "Python library",
  node_package: "Node package",
  program: "Program",
  path: "File or folder",
  not_bash: "Wrong shell",
  not_powershell: "Wrong shell",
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

function about({ kind, project, times, chats, since_ms, place }: Row) {
  const where = [KINDS[kind], project && `in ${project}`, place.name && `on ${place.name}`].filter(Boolean).join(" ");
  return `${where} · ${counted(times, "time")} in ${counted(chats, "chat")} · since ${day(since_ms)}`;
}

/** The few things the owner's Claudes fail on most, on all devices together, each with its fix. */
export function TripList(props: { places: TripPlace[] }) {
  const [found, setFound] = createSignal<ReadonlyMap<string, Trip[]>>(new Map());
  const [note, setNote] = createSignal<string>();
  let left = false;
  onCleanup(() => (left = true));

  async function load(place: TripPlace) {
    // One that is away, or has a Feresa from before the list, has nothing to show.
    const trips = await place.conn.request("trips.list", {}).catch(() => []);
    if (!left) setFound((now) => new Map(now).set(place.id, trips));
  }
  const reached = createMemo(() => props.places.map((place) => place.id).join(" "));
  createEffect(on(reached, () => props.places.forEach((place) => void load(place))));

  const rows = createMemo(() =>
    props.places
      .flatMap((place) => (found().get(place.id) ?? []).map((trip): Row => ({ ...trip, id: `${place.id} ${trip.id}`, place, trip })))
      .sort((a, b) => b.times - a.times)
      .slice(0, SHOWN),
  );

  function TripRow(own: { row: Row }) {
    const ask = createAsk();
    const [installed, setInstalled] = createSignal(false);
    const { place, trip } = own.row;
    const params = { trip_id: trip.id };
    const install = () =>
      ask.run(async () => {
        const { after_restart } = await place.conn.request("trips.install", params);
        setInstalled(true);
        if (after_restart) setNote(`${trip.name} is installed. Chats find it once ${place.name ?? "this PC"} has restarted.`);
        await new Promise((done) => setTimeout(done, SAY_INSTALLED_MS));
        await load(place);
      });
    const clear = () =>
      ask.run(async () => {
        await place.conn.request("trips.clear", params);
        await load(place);
      });
    const plain = () => own.row.kind === "python_library" || own.row.kind === "node_package";
    return (
      <li class="trip ui-row">
        <div class="ui-grow">
          <p class="trip-name ui-cut">
            <Show when={plain()} fallback={<code>{own.row.name}</code>}>
              {own.row.name}
            </Show>{" "}
            {FAILS[own.row.kind]}
          </p>
          <p class="trip-about ui-cut">{about(own.row)}</p>
          <Alert class="trip-problem" text={ask.problem()} />
        </div>
        <Show when={own.row.install}>
          {(command) => (
            <span title={command()}>
              <Button kind="primary" size="sm" label={`Install ${own.row.name}`} disabled={ask.busy()} onClick={() => void install()}>
                {installed() ? "Installed" : ask.busy() ? "Installing…" : "Install"}
              </Button>
            </span>
          )}
        </Show>
        <IconButton icon="close" class="trip-clear" label={`Take ${own.row.name} off the list`} title="Take off the list" disabled={ask.busy()} onClick={() => void clear()} />
      </li>
    );
  }

  return (
    <div class="trips-place">
      <Show when={rows().length > 0 || note()}>
        <section class="trips card card-flush" aria-label="Claude keeps failing on">
          <Show when={rows().length > 0}>
            <h2 class="trips-title">Claude keeps failing on</h2>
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
