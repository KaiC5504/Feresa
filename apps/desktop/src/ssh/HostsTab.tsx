import { createSignal, For, onMount, Show } from "solid-js";
import type { Attempt } from "../flows/Notice";
import { ago } from "../github/format";
import { Icon } from "../ui/Icon";
import { Skeleton } from "../ui/Skeleton";
import type { Hosts } from "./hosts";
import "./HostsTab.css";

/** The hosts to open a tab on. */
export function HostsTab(props: { hosts: Hosts; attempt: Attempt; onPick(host: string): Promise<void> }) {
  const [reaching, setReaching] = createSignal<string>();
  onMount(() => void props.attempt("Could not read the SSH settings.", () => props.hosts.look()));

  function when(host: string) {
    if (reaching() === host) return "Connecting…";
    const at = props.hosts.usedAt(host);
    return at === undefined ? "Not used yet" : `Used ${ago(at, Date.now())}`;
  }

  async function pick(host: string) {
    if (reaching() !== undefined) return;
    setReaching(host);
    await props.onPick(host);
    setReaching(undefined);
  }

  return (
    <div class="hosts-tab">
      <div class="hosts-column">
        <Show
          when={props.hosts.names()?.length !== 0}
          fallback={
            <>
              <h2 class="hosts-title">No hosts yet</h2>
              <p class="hosts-none">
                Hosts come from this PC’s SSH settings. Add a “Host” to <code>~/.ssh/config</code> and open this tab again.
              </p>
            </>
          }
        >
          <h2 class="hosts-title">Which host?</h2>
          <div class="hosts-cards" aria-busy={props.hosts.names() === undefined}>
            <For
              each={props.hosts.names()}
              fallback={<For each={[0, 1, 2]}>{() => <Skeleton height="102px" radius="14px" />}</For>}
            >
              {(host) => (
                <button
                  type="button"
                  class="hosts-card"
                  classList={{ "is-reached-for": reaching() === host }}
                  aria-disabled={reaching() !== undefined}
                  onClick={() => void pick(host)}
                >
                  <Icon name="server" />
                  <span class="hosts-name" title={host}>
                    {host}
                  </span>
                  <span class="hosts-when" role={reaching() === host ? "status" : undefined}>
                    {when(host)}
                  </span>
                </button>
              )}
            </For>
          </div>
        </Show>
      </div>
    </div>
  );
}
