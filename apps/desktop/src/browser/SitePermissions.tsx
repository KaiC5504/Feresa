import { createSignal, For, onMount, Show } from "solid-js";
import type { Browsing } from "./browsing";
import { Middle } from "./Entry";
import { Popup } from "./Popup";
import type { SitePermission } from "./shell";
import { shownSite } from "./site";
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

/** What the site may use, as the owner answered it, and a way to change each answer. */
export function SitePermissions(props: { site: string; browsing: Browsing; anchor(): HTMLElement }) {
  const [answers, setAnswers] = createSignal<{ permission: SitePermission; allowed: boolean | null }[]>();
  onMount(() =>
    props.browsing.permissions(props.site).then(setAnswers, () => setAnswers([])),
  );

  const change = (permission: SitePermission, allowed: boolean | null) =>
    props.browsing.attempt("The permission was not changed.", async () => {
      await props.browsing.setPermission(props.site, permission, allowed);
      setAnswers((all) => all?.map((answer) => (answer.permission === permission ? { permission, allowed } : answer)));
    });

  return (
    <Popup label="Site permissions" class="page-pop-site" anchor={props.anchor} browsing={props.browsing}>
      <h2 class="page-pop-head page-pop-title">
        <Middle text={shownSite(props.site)} host />
      </h2>
      <Show when={answers()?.length === 0}>
        <p class="entry-none">This site has asked for nothing yet.</p>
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
