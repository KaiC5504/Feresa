import { For, Show } from "solid-js";
import type { SshTransfer } from "../protocol/SshTransfer";
import { Icon } from "../ui/Icon";
import { IconButton } from "../ui/IconButton";
import type { Hosts } from "./hosts";
import { shortPath } from "./paths";
import "./Transfers.css";

/** The files on their way to and from a host, under its folders. */
export function Transfers(props: { hosts: Hosts; host: string; home?: string }) {
  const ids = () => props.hosts.transfersOf(props.host).map((one) => one.id);
  const of = (id: string) => props.hosts.transfersOf(props.host).find((one) => one.id === id);
  const part = (one: SshTransfer) => (one.total === 0 ? 0 : one.done / one.total);
  function says(one: SshTransfer): string {
    if (one.state === "failed") return one.message ?? "It did not work.";
    if (one.state === "done") return one.way === "save" ? "Saved to Downloads" : `Sent to ${shortPath(one.folder, props.home)}`;
    return `${Math.floor(part(one) * 100)}%`;
  }
  return (
    <Show when={ids().length > 0}>
      <ul class="transfers" aria-label="Files on their way">
        <For each={ids()}>
          {(id) => (
            <Show when={of(id)}>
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
                      onClick={() => (one().state === "running" ? props.hosts.stop(id) : props.hosts.dismiss(id))}
                    >
                      <Icon name="close" small />
                    </IconButton>
                  </Show>
                  <Show when={one().state === "running"}>
                    <span class="transfer-bar" style={{ scale: `${part(one())} 1` }} />
                  </Show>
                </li>
              )}
            </Show>
          )}
        </For>
      </ul>
    </Show>
  );
}
