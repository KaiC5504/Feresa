import { createEffect, createSignal, For, on, Show } from "solid-js";
import type { Browsing } from "./browsing";
import { Choices } from "./Choices";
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
const ON = [
  [true, "On"],
  [false, "Off"],
] as const;
const ANSWERS = [
  [true, "Allow"],
  [false, "Block"],
  [null, "Ask"],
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
      <h2 class="page-pop-head in-row page-pop-title">
        {shownOrigin(props.site)}
      </h2>
      <Show when={blocksAds() !== null}>
        <Choices class="site-permission in-row" label="Block ads" all={ON} chosen={blocksAds()} onChoose={changeAds}>
          <span>Block ads</span>
        </Choices>
      </Show>
      <Show when={answers()?.length === 0}>
        <p class="entry-none">This site has asked for nothing yet.</p>
      </Show>
      <Show when={failed()}>
        <p class="entry-none">The permissions could not be read.</p>
      </Show>
      <For each={answers()?.map((answer) => answer.permission)}>
        {(permission) => (
          <Choices
            class="site-permission in-row"
            label={NAMES[permission]}
            all={ANSWERS}
            chosen={answers()?.find((answer) => answer.permission === permission)?.allowed}
            onChoose={(allowed) => void change(permission, allowed)}
          >
            <span>{NAMES[permission]}</span>
          </Choices>
        )}
      </For>
    </Popup>
  );
}
