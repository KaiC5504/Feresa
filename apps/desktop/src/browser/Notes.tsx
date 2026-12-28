import { createSignal, onCleanup, Show } from "solid-js";
import type { Attempt } from "../flows/Notice";
import { Icon } from "../ui/Icon";
import type { Browsing } from "./browsing";
import { createHolds, SendCard, WorkCard } from "./Cards";
import type { ClaudeWork, ClaudeWorks } from "./works";

const SAVED_MS = 5_000;

/** Saves a picture of what a tab shows, and has the file's name for a while after. */
export function createSaving(attempt: Attempt, picture: () => Promise<string>) {
  const [isSaving, setSaving] = createSignal(false);
  const [saved, setSaved] = createSignal<string>();
  let goes: number | undefined;
  onCleanup(() => clearTimeout(goes));
  const save = () =>
    void attempt("The picture was not saved.", async () => {
      setSaving(true);
      try {
        setSaved(await picture());
        clearTimeout(goes);
        goes = window.setTimeout(setSaved, SAVED_MS);
      } finally {
        setSaving(false);
      }
    });
  return { isSaving, saved, save };
}

/** What floats over a simulator, a screen or an app at its top right. */
export function Notes(props: {
  /** Names Claude's card. */
  label: string;
  /** The tab, as `sending` knows it. */
  tab: string;
  browsing: Browsing;
  claude?: Pick<ClaudeWorks, "takeOver" | "giveBack" | "stop">;
  at?: { work: ClaudeWork; command: boolean };
  /** The file that a picture was saved in just now. */
  saved?: string;
}) {
  let column!: HTMLDivElement;
  const hold = createHolds(() => column);
  return (
    <div class="page-notes page-notes-narrow" ref={column}>
      <Show when={props.at}>
        {(at) => <WorkCard label={props.label} work={at().work} command={at().command} hold={hold} claude={props.claude!} browsing={props.browsing} />}
      </Show>
      <Show when={props.browsing.sending.thing(props.tab)} keyed>
        {(thing) => <SendCard thing={thing} page={props.tab} hold={hold} browsing={props.browsing} />}
      </Show>
      <Show when={props.saved}>
        {(file) => (
          <div class="popover page-note" role="status">
            <Icon name="photo" />
            <span class="page-note-what">Saved in Downloads: {file()}</span>
          </div>
        )}
      </Show>
    </div>
  );
}
