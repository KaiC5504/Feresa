import { Show } from "solid-js";
import type { SshTransfer } from "../protocol/SshTransfer";
import { Each, idOf } from "../ui/Each";
import { Icon } from "../ui/Icon";
import { IconButton } from "../ui/IconButton";
import type { Hosts } from "./hosts";
import { shortPath } from "./paths";
import "./Transfers.css";

/** The files on their way to and from a host, under its folders. */
export function Transfers(props: { hosts: Hosts; host: string; home?: string }) {
  const all = () => props.hosts.transfersOf(props.host);
  const part = (one: SshTransfer) => (one.total === 0 ? 0 : one.done / one.total);
  function says(one: SshTransfer): string {
    if (one.state === "failed") return one.message ?? "It did not work.";
    if (one.state === "done") return one.way === "save" ? "Saved to Downloads" : `Sent to ${shortPath(one.folder, props.home)}`;
    return `${Math.floor(part(one) * 100)}%`;
  }
  return (
    <Show when={all().length > 0}>
      <ul class="transfers" aria-label="Files on their way">
        <Each of={all()} key={idOf}>
          {(one) => (
            <li class="transfer ui-row" classList={{ "is-failed": one().state === "failed" }}>
              <Icon name={one().way === "save" ? "download" : "upload"} />
              <div class="transfer-words ui-grow">
                <span class="transfer-name ui-cut" title={one().name}>
                  {one().name}
                </span>
                <span class="transfer-says" role={one().state === "running" ? undefined : "status"}>
                  {says(one())}
                </span>
              </div>
              <Show when={one().state !== "done"}>
                <IconButton
                  class="host-button"
                  label={one().state === "running" ? `Stop ${one().name}` : "Dismiss"}
                  title={one().state === "running" ? "Stop" : "Dismiss"}
                  onClick={() => (one().state === "running" ? props.hosts.stop(one().id) : props.hosts.dismiss(one().id))}
                >
                  <Icon name="close" small />
                </IconButton>
              </Show>
              <Show when={one().state === "running"}>
                <span class="transfer-bar" style={{ scale: `${part(one())} 1` }} />
              </Show>
            </li>
          )}
        </Each>
      </ul>
    </Show>
  );
}
