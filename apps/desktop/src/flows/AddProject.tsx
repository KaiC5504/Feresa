import { createSignal, Show } from "solid-js";
import { messageOf } from "../state/app";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";
import "./flows.css";

/** The host's folder picker, then `project.add`; a failure shows under the button that started it. */
export function AddProject(props: {
  pickFolder(): Promise<string | undefined>;
  addProject(path: string): Promise<void>;
  /** The folder icon alone, its label given only as its name and on hover. */
  icon?: boolean;
  label?: string;
}) {
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string>();
  const label = () => props.label ?? "Add a project folder";

  let picking = false;

  async function add() {
    if (picking || busy()) return;
    // Not yet busy: a disabled button could not take the focus back from the picker.
    picking = true;
    setError(undefined);
    try {
      const path = await props.pickFolder();
      if (path === undefined) return;
      setBusy(true);
      await props.addProject(path);
    } catch (failure) {
      setError(messageOf(failure));
    } finally {
      picking = false;
      setBusy(false);
    }
  }

  return (
    <div class="add-project">
      <Show
        when={props.icon}
        fallback={
          <Button kind="primary" disabled={busy()} onClick={() => void add()}>
            <Icon name="plus" />
            {label()}
          </Button>
        }
      >
        <button type="button" aria-label={label()} title={label()} disabled={busy()} onClick={() => void add()}>
          <Icon name="folder-plus" />
        </button>
      </Show>
      <Show when={error()}>
        <p class="flow-error" role="alert">
          {error()}
        </p>
      </Show>
    </div>
  );
}
