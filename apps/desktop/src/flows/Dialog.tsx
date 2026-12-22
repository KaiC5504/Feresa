import { createResource, createSignal, createUniqueId, For, type JSX, Show } from "solid-js";
import type { DeleteCheck } from "../protocol/DeleteCheck";
import type { Session } from "../protocol/Session";
import { messageOf } from "../state/app";
import { Button } from "../ui/Button";
import { Modal } from "./Modal";
import "./flows.css";

function Dialog(props: {
  title: string;
  error?: string;
  busy: boolean;
  onClose(): void;
  children: JSX.Element;
  actions: JSX.Element;
}) {
  const titleId = createUniqueId();
  const bodyId = createUniqueId();
  return (
    <Modal class="dialog" labelledBy={titleId} describedBy={bodyId} busy={props.busy} onClose={props.onClose}>
      <h2 id={titleId} class="dialog-title">
        {props.title}
      </h2>
      <div id={bodyId} class="dialog-body">
        {props.children}
      </div>
      <Show when={props.error}>
        <p class="flow-error" role="alert">
          {props.error}
        </p>
      </Show>
      <div class="dialog-actions">{props.actions}</div>
    </Modal>
  );
}

/** Asks before something is removed; stays open with the reason if it fails. */
export function ConfirmDialog(props: {
  title: string;
  body?: string;
  /** What would be lost, by name, under a line that says so. */
  losses?: { lead: string; names: string[] };
  action: string;
  cancel?: string;
  onConfirm(): Promise<void>;
  onClose(): void;
  /** A second way forward beside the action, such as doing it later. */
  secondary?: { label: string; onClick(): void };
}) {
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string>();

  async function confirm() {
    setBusy(true);
    setError(undefined);
    try {
      await props.onConfirm();
      props.onClose();
    } catch (failure) {
      setError(messageOf(failure));
      setBusy(false);
    }
  }

  return (
    <Dialog
      title={props.title}
      error={error()}
      busy={busy()}
      onClose={props.onClose}
      actions={
        <>
          <Button disabled={busy()} onClick={props.onClose}>
            {props.cancel ?? "Cancel"}
          </Button>
          <Show when={props.secondary}>
            {(secondary) => (
              <Button disabled={busy()} onClick={() => secondary().onClick()}>
                {secondary().label}
              </Button>
            )}
          </Show>
          <span class="dialog-danger">
            <Button disabled={busy()} onClick={() => void confirm()}>
              {props.action}
            </Button>
          </span>
        </>
      }
    >
      <Show when={props.body}>
        <p>{props.body}</p>
      </Show>
      <Show when={props.losses?.names.length}>
        <p class="dialog-lead">{props.losses!.lead}</p>
        <ul class="dialog-losses dialog-names">
          <For each={props.losses!.names}>{(name) => <li>{name}</li>}</For>
        </ul>
      </Show>
    </Dialog>
  );
}

export function RenameDialog(props: {
  title: string;
  heading?: string;
  onRename(title: string): Promise<void>;
  onClose(): void;
}) {
  const [value, setValue] = createSignal(props.title);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string>();
  const inputId = createUniqueId();
  const clean = () => value().trim();

  async function save() {
    if (clean() === "" || busy()) return;
    setBusy(true);
    setError(undefined);
    try {
      await props.onRename(clean());
      props.onClose();
    } catch (failure) {
      setError(messageOf(failure));
      setBusy(false);
    }
  }

  return (
    <Dialog
      title={props.heading ?? "Rename session"}
      error={error()}
      busy={busy()}
      onClose={props.onClose}
      actions={
        <>
          <Button disabled={busy()} onClick={props.onClose}>
            Cancel
          </Button>
          <Button kind="primary" disabled={busy() || clean() === ""} onClick={() => void save()}>
            Rename
          </Button>
        </>
      }
    >
      <label class="dialog-label" for={inputId}>
        Name
      </label>
      <input
        id={inputId}
        class="dialog-input"
        data-autofocus
        value={value()}
        onInput={(event) => setValue(event.currentTarget.value)}
        onKeyDown={(event) => {
          if (event.key === "Enter") void save();
        }}
        onFocus={(event) => event.currentTarget.select()}
      />
    </Dialog>
  );
}

const count = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

/** Deleting a session in a worktree Feresa made: says what would be lost before the folder goes. */
export function DeleteWorktreeDialog(props: {
  session: Session;
  check(): Promise<DeleteCheck>;
  onDelete(options: { deleteBranch: boolean; force: boolean }): Promise<void>;
  onClose(): void;
}) {
  const [check, { refetch }] = createResource(() => props.check());
  const [deleteBranch, setDeleteBranch] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string>();
  const tickId = createUniqueId();
  const worktree = () => (check.state === "ready" ? check().worktree : undefined);
  const unknown = () => check.state === "errored";
  /** Empty when there is none left to delete. */
  const branch = () =>
    check.state === "ready" ? (check().worktree?.branch ?? "") : (props.session.worktree?.branch ?? "");
  // A tick made before the check answered stays set once the branch turns out to be the owner's.
  const deletesBranch = () => deleteBranch() && !unknown() && !worktree()?.branch_kept && branch() !== "";
  const wouldLose = () => {
    if (unknown()) return true;
    const w = worktree();
    if (w === undefined) return false;
    return w.uncommitted > 0 || w.unbranched > 0 || (deletesBranch() && (!w.merged || w.unpushed > 0));
  };
  const failed = () => (check.state === "errored" ? messageOf(check.error) : undefined);

  async function confirm() {
    setBusy(true);
    setError(undefined);
    try {
      await props.onDelete({ deleteBranch: deletesBranch(), force: wouldLose() });
      props.onClose();
    } catch (failure) {
      setError(messageOf(failure));
      setBusy(false);
      // What would be lost can have changed since, and the next press must agree to that.
      void refetch();
    }
  }

  return (
    <Dialog
      title={`Delete “${props.session.title}”?`}
      error={error() ?? failed()}
      busy={busy()}
      onClose={props.onClose}
      actions={
        <>
          <Button disabled={busy()} onClick={props.onClose}>
            Cancel
          </Button>
          <span class="dialog-danger">
            <Button disabled={busy() || check.loading} onClick={() => void confirm()}>
              {wouldLose() ? "Delete anyway" : "Delete session"}
            </Button>
          </span>
        </>
      }
    >
      <Show
        when={check.state === "ready" && check().shared}
        fallback={<p>Its chats and its worktree folder are removed.</p>}
      >
        <p>Its chats are removed. Its worktree folder stays: another session works in it.</p>
      </Show>
      <Show when={worktree()}>
        {(w) => (
          <ul class="dialog-losses">
            <Show when={w().uncommitted > 0}>
              <li>{count(w().uncommitted, "file not committed", "files not committed")}</li>
            </Show>
            <Show when={w().unbranched > 0}>
              <li>{count(w().unbranched, "commit found nowhere else", "commits found nowhere else")}</li>
            </Show>
            <Show when={w().unpushed > 0}>
              <li>{count(w().unpushed, "commit not pushed", "commits not pushed")}</li>
            </Show>
            <Show when={deletesBranch() && !w().merged}>
              <li>Branch {w().branch} not merged</li>
            </Show>
          </ul>
        )}
      </Show>
      <Show when={!unknown() && branch() !== ""}>
        <Show
          when={!worktree()?.branch_kept}
          fallback={<p>Branch {branch()} stays: it was yours before this session.</p>}
        >
          <label class="dialog-tick" for={tickId}>
            <input
              id={tickId}
              type="checkbox"
              checked={deleteBranch()}
              disabled={busy()}
              onChange={(event) => setDeleteBranch(event.currentTarget.checked)}
            />
            Also delete branch {branch()}
          </label>
        </Show>
      </Show>
    </Dialog>
  );
}
