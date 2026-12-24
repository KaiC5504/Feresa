import { createSignal } from "solid-js";
import { Dialog } from "../flows/Dialog";
import { Button } from "../ui/Button";

/** Before a tab with unsaved text closes. */
export function UnsavedDialog(props: {
  name: string;
  /** False when it could not be saved; its tab then says why. */
  onSave(): Promise<boolean>;
  onDrop(): void;
  onClose(): void;
}) {
  const [busy, setBusy] = createSignal(false);
  async function save() {
    setBusy(true);
    await props.onSave();
    props.onClose();
  }
  return (
    <Dialog
      title={`Save “${props.name}” first?`}
      busy={busy()}
      onClose={props.onClose}
      actions={
        <>
          <Button disabled={busy()} onClick={props.onClose}>
            Cancel
          </Button>
          <span class="dialog-danger">
            <Button
              disabled={busy()}
              onClick={() => {
                props.onDrop();
                props.onClose();
              }}
            >
              Don’t save
            </Button>
          </span>
          <Button kind="primary" disabled={busy()} onClick={() => void save()}>
            Save
          </Button>
        </>
      }
    >
      <p>What you typed in it is not saved yet.</p>
    </Dialog>
  );
}
