import { createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import { ConfirmDialog } from "../flows/Dialog";
import { ago } from "../github/format";
import type { PairedPhone } from "../protocol/PairedPhone";
import type { PhoneLink } from "../protocol/PhoneLink";
import { useNow } from "../state/clock";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";
import { Skeleton } from "../ui/Skeleton";
import { AddPhone } from "./AddPhone";
import { PushKeyCard } from "./PushKeyCard";
import type { PhoneStore } from "./store";
import "../flows/flows.css";
import "../ui/Card.css";
import "./PhonePage.css";

const LINKS: Record<Exclude<PhoneLink, "away">, string> = {
  same_network: "Connected now, same network",
  internet: "Connected now, over the internet",
  relay: "Connected now, through a relay",
};

const sameIds = (a: readonly string[], b: readonly string[]) => a.length === b.length && a.every((id, i) => id === b[i]);

/** Where an iPhone is paired with this PC, and the key that lets the PC notify it. */
export function PhonePage(props: { store: PhoneStore; onBack(): void }) {
  const store = props.store;
  const now = useNow();
  const [removing, setRemoving] = createSignal<PairedPhone>();
  const phones = () => store.status()?.phones ?? [];
  // By id, so a phone that comes or goes changes its line and not its row.
  const ids = createMemo(() => phones().map((p) => p.id), [], { equals: sameIds });
  let heading!: HTMLHeadingElement;

  store.open();
  onCleanup(store.close);

  const linkOf = (phone: PairedPhone) => {
    // With the core away nobody knows whether it is still connected.
    if (phone.link !== "away" && !store.away()) return LINKS[phone.link];
    return phone.last_seen_ms === undefined
      ? `Paired ${ago(phone.paired_ms, now())}, not seen since`
      : `Last seen ${ago(phone.last_seen_ms, now())}`;
  };

  const unknown = () => (
    <Show when={store.away() || store.problem() !== undefined} fallback={<Skeleton width="60%" />}>
      <p class="phone-none">Not known until Feresa's core answers.</p>
    </Show>
  );

  return (
    <section class="phone-page" aria-label="Phone">
      <div class="phone-column">
        <button type="button" class="phone-back ui-inline" onClick={() => props.onBack()}>
          <Icon name="back" />
          Devices
        </button>
        <h1 class="phone-title">Phone</h1>
        <p class="phone-lead">Read and answer your agents from your iPhone. Paired here, it reaches your other paired devices too.</p>
        <Show when={!store.away() && store.status()?.problem}>
          {(problem) => (
            <p class="phone-problem" role="status">
              <span class="banner-dot" aria-hidden="true" />
              {problem()}
            </p>
          )}
        </Show>
        <div class="phone-cards">
          <AddPhone store={store} />
          <div class="phone-side ui-stack ui-grow">
            <section class="card" aria-labelledby="phone-list-title">
              <h2 ref={heading} id="phone-list-title" tabindex="-1">
                Your phones
              </h2>
              <Show when={store.status()} fallback={unknown()}>
                <Show when={phones().length > 0} fallback={<p class="phone-none">None yet.</p>}>
                  <ul class="ui-list">
                    <For each={ids()}>
                      {(id) => {
                        const phone = createMemo<PairedPhone>((last) => phones().find((p) => p.id === id) ?? last!);
                        return (
                          <li class="phone-row ui-row">
                            <Icon name="phone" />
                            <div class="phone-row-text ui-grow">
                              <span class="phone-name">{phone().name}</span>
                              <small>{linkOf(phone())}</small>
                            </div>
                            <Button
                              kind="ghost"
                              label={`Remove ${phone().name}`}
                              disabled={store.away()}
                              onClick={() => setRemoving(phone())}
                            >
                              Remove
                            </Button>
                          </li>
                        );
                      }}
                    </For>
                  </ul>
                </Show>
              </Show>
            </section>
            <section class="card" aria-labelledby="phone-push-title">
              <h2 id="phone-push-title">Notifications</h2>
              <Show when={store.status()} fallback={unknown()}>
                <PushKeyCard store={store} />
              </Show>
            </section>
            <p class="phone-awake">While a phone is paired, this PC stays awake, a laptop only while it is plugged in. Its screen can still turn off.</p>
          </div>
        </div>
      </div>
      <Show when={removing()} keyed>
        {(phone) => (
          <ConfirmDialog
            title={`Remove “${phone.name}”?`}
            body="It can no longer reach this device or any of your others. To use it again, scan a new code."
            action="Remove"
            onConfirm={() => store.remove(phone.id)}
            onClose={() => {
              setRemoving();
              // The button that asked went with its phone.
              if (!phones().some((p) => p.id === phone.id)) heading.focus();
            }}
          />
        )}
      </Show>
    </section>
  );
}
