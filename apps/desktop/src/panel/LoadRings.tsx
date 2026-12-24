import { For, Show } from "solid-js";
import { useConnection } from "../client/connection";
import { shownSize } from "../picker/listing";
import type { Drive } from "../protocol/Drive";
import { createLoad } from "./loadStore";
import "./load.css";

/** Its circumference is 100, so a dash is as long as its percent. */
const RADIUS = 15.9;
const GB = 1024 ** 3;

function Ring(props: { name: string; percent: number | undefined; value: string | undefined; high: boolean | undefined }) {
  return (
    <div class="load-part" classList={{ "load-high": props.high }}>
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

/** How busy the PC is, or the other `device` a session runs on, at the very bottom of the right panel. */
export function LoadRings(props: { workdir: string | undefined; device?: string }) {
  const load = createLoad(useConnection());
  const driveNamed = (letter: string | undefined) => load()?.drives.find((d) => d.letter === letter);
  const own = () => driveNamed(/^[a-z](?=:)/i.exec(props.workdir ?? "")?.[0].toUpperCase());
  const temp = () => {
    const drive = driveNamed(load()?.temp_drive);
    return drive?.letter === own()?.letter ? undefined : drive;
  };
  const share = (part: number, whole: number) => Math.round((part / whole) * 100);
  const ram = () => {
    const now = load();
    return now && share(now.ram_used, now.ram_total);
  };
  const percent = (value: number | undefined) => (value === undefined ? undefined : `${value}%`);
  const used = (drive: Drive | undefined) => drive && share(drive.total - drive.free, drive.total);
  const left = (drive: Drive) => `${shownSize(drive.free)} left of ${shownSize(drive.total)}`;
  const details = () => {
    const now = load();
    if (now === undefined) return [];
    const rows = [
      ...(props.device === undefined ? [] : [["Device", props.device]]),
      ["CPU", `${now.cpu}% of ${now.threads} threads`],
      ["RAM", `${(now.ram_used / GB).toFixed(1)} of ${(now.ram_total / GB).toFixed(1)} GB`],
    ];
    const [here, files] = [own(), temp()];
    if (here) rows.push([`${here.letter}: (this session)`, left(here)]);
    if (files) rows.push([`${files.letter}: (temporary files)`, left(files)]);
    return rows;
  };

  return (
    <div class="load motion-piece">
      <div class="load-parts" role="group" aria-label={`${props.device ?? "PC"} load`} aria-describedby="load-details" tabindex="0">
        <Ring name="CPU" percent={load()?.cpu} value={percent(load()?.cpu)} high={load()?.cpu_high} />
        <Ring name="RAM" percent={ram()} value={percent(ram())} high={load()?.ram_high} />
        <Ring name="Disk" percent={used(own())} value={shownSize(own()?.free) || undefined} high={own()?.low} />
      </div>
      <Show when={load()}>
        <div class="load-details" id="load-details" role="tooltip">
          <For each={details()}>
            {([name, value]) => (
              <div>
                <span>{name}</span>
                <span>{value}</span>
              </div>
            )}
          </For>
        </div>
      </Show>
    </div>
  );
}
