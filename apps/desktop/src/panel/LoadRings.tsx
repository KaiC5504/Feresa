import { createMemo, createSignal, Index, Show } from "solid-js";
import { useConnection } from "../client/connection";
import { shownSize } from "../picker/listing";
import type { Drive } from "../protocol/Drive";
import type { Load } from "../protocol/Load";
import { createLoad } from "./loadStore";
import "./load.css";

/** Its circumference is 100, so a dash is as long as its percent. */
const RADIUS = 15.9;
const GB = 1024 ** 3;

function Ring(props: { name: string; percent: number | undefined; value: string | undefined; high: boolean | undefined }) {
  return (
    <div class="load-part ui-row" classList={{ "load-high": props.high }}>
      <svg class="load-ring" viewBox="0 0 36 36" aria-hidden="true">
        <circle cx="18" cy="18" r={RADIUS} />
        <Show when={props.percent !== undefined}>
          <circle cx="18" cy="18" r={RADIUS} style={{ "stroke-dasharray": `${props.percent} 100` }} />
        </Show>
      </svg>
      <div>
        <span class="load-name">{props.name}</span>
        <span class="load-value">{props.value ?? "–"}</span>
      </div>
    </div>
  );
}

/** A folder on this device, and whether it is the session's own or its project's. */
export interface FolderHere {
  path: string;
  of: "session" | "project";
}

/** How busy this device is, whichever one the session runs on. Without a `folder`, Disk is the drive of temporary files. */
export function LoadRings(props: { folder: FolderHere | undefined }) {
  const load = createLoad(useConnection());
  const driveOf = (letter: string | undefined, now = load()) => now?.drives.find((d) => d.letter === letter);
  const ownLetter = () => /^[a-z](?=:)/i.exec(props.folder?.path ?? "")?.[0].toUpperCase();
  const disk = () => driveOf(props.folder === undefined ? load()?.temp_drive : ownLetter());
  const share = (part: number, whole: number) => Math.round((part / whole) * 100);
  const ram = () => {
    const now = load();
    return now && share(now.ram_used, now.ram_total);
  };
  const percent = (value: number | undefined) => (value === undefined ? undefined : `${value}%`);
  const used = (drive: Drive | undefined) => drive && share(drive.total - drive.free, drive.total);
  const left = (drive: Drive) => `${shownSize(drive.free)} left of ${shownSize(drive.total)}`;
  const [pointed, setPointed] = createSignal(false);
  const [focused, setFocused] = createSignal(false);
  // Out of sight the details keep the reading they have: each new one would have the page laid out again.
  const read = createMemo<Load | undefined>((before) => (before && !pointed() && !focused() ? before : load()));
  const details = () => {
    const now = read();
    if (now === undefined) return [];
    const rows = [
      ["CPU", `${now.cpu}% of ${now.threads} threads`],
      ["RAM", `${(now.ram_used / GB).toFixed(1)} of ${(now.ram_total / GB).toFixed(1)} GB`],
    ];
    const [here, files] = [driveOf(ownLetter(), now), driveOf(now.temp_drive, now)];
    if (here) rows.push([`${here.letter}: (this ${props.folder!.of})`, left(here)]);
    if (files && files.letter !== here?.letter) rows.push([`${files.letter}: (temporary files)`, left(files)]);
    return rows;
  };

  return (
    <div class="load motion-piece">
      <div
        class="load-parts"
        role="group"
        aria-label="PC load"
        aria-describedby="load-details"
        tabindex="0"
        onPointerEnter={() => setPointed(true)}
        onPointerLeave={() => setPointed(false)}
        onFocus={() => setFocused(true)}
        onBlur={() => setFocused(false)}
      >
        <Ring name="CPU" percent={load()?.cpu} value={percent(load()?.cpu)} high={load()?.cpu_high} />
        <Ring name="RAM" percent={ram()} value={percent(ram())} high={load()?.ram_high} />
        <Ring name="Disk" percent={used(disk())} value={shownSize(disk()?.free) || undefined} high={disk()?.low} />
      </div>
      <Show when={load()}>
        <div class="load-details" id="load-details" role="tooltip">
          <Index each={details()}>
            {(row) => (
              <div>
                <span>{row()[0]}</span>
                <span>{row()[1]}</span>
              </div>
            )}
          </Index>
        </div>
      </Show>
    </div>
  );
}
