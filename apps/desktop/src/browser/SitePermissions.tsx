import { createEffect, createSignal, For, on, Show } from "solid-js";
import type { Browsing } from "./browsing";
import { Popup } from "./Popup";
import type { SitePermission } from "./shell";
import { shownOrigin } from "./site";
import "./SitePermissions.css";

const NAMES: Record<SitePermission, string> = {
  camera: "Camera",
  microphone: "Microphone",
  location: "Location",
  notifications: "Notifications",
  clipboard: "Read the clipboard",
};
const CHOICES = [
  { label: "Allow", allowed: true },
  { label: "Block", allowed: false },
  { label: "Ask", allowed: null },
] as const;

/** Whether its ads are blocked, what the site may use, as the owner answered it, and a way to change each. */
export function SitePermissions(props: { page: string; site: string; browsing: Browsing; anchor(): HTMLElement }) {
  const [answers, setAnswers] = createSignal<{ permission: SitePermission; allowed: boolean | null }[]>();
  const [failed, setFailed] = createSignal(false);
  const [blocksAds, setBlocksAds] = createSignal<boolean | null>(null);
  let asked = 0;

  async function read() {
    const mine = ++asked;
    const now = await props.browsing.permissions(props.site).catch(() => undefined);
    if (mine !== asked) return;
    setAnswers(now);
    setFailed(now === undefined);
  }
  // A card can be answered while this is open.
  createEffect(on(props.browsing.answered, () => void read()));

  void props.browsing
    .blocksAds(props.site)
    .then(setBlocksAds)
    .catch(() => {});

  const changeAds = (on: boolean) => {
    if (blocksAds() === on) return;
    void props.browsing.attempt("Ad blocking was not changed.", async () => {
      await props.browsing.setBlocksAds(props.page, props.site, on);
      setBlocksAds(on);
    });
  };
  const change = (permission: SitePermission, allowed: boolean | null) =>
    props.browsing.attempt("The permission was not changed.", async () => {
      await props.browsing.setPermission(props.site, permission, allowed);
      setAnswers((all) => all?.map((answer) => (answer.permission === permission ? { permission, allowed } : answer)));
    });

  return (
    <Popup label="Site permissions" class="page-pop-site" anchor={props.anchor} browsing={props.browsing}>
      <h2 class="page-pop-head page-pop-title">
        {shownOrigin(props.site)}
      </h2>
      <Show when={blocksAds() !== null}>
        <div class="site-permission" role="group" aria-label="Block ads">
          <span>Block ads</span>
          <For each={[true, false]}>
            {(on) => (
              <button type="button" aria-pressed={blocksAds() === on} onClick={() => changeAds(on)}>
                {on ? "On" : "Off"}
              </button>
            )}
          </For>
        </div>
      </Show>
      <Show when={answers()?.length === 0}>
        <p class="entry-none">This site has asked for nothing yet.</p>
      </Show>
      <Show when={failed()}>
        <p class="entry-none">The permissions could not be read.</p>
      </Show>
      <For each={answers()?.map((answer) => answer.permission)}>
        {(permission) => (
          <div class="site-permission" role="group" aria-label={NAMES[permission]}>
            <span>{NAMES[permission]}</span>
            <For each={CHOICES}>
              {(choice) => (
                <button
                  type="button"
                  aria-pressed={answers()?.find((answer) => answer.permission === permission)?.allowed === choice.allowed}
                  onClick={() => void change(permission, choice.allowed)}
                >
                  {choice.label}
                </button>
              )}
            </For>
          </div>
        )}
      </For>
    </Popup>
  );
}
