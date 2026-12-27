import { createEffect, createResource, createSignal, createUniqueId, For, type JSX, on, onCleanup, Show } from "solid-js";
import { shownSize } from "../picker/listing";
import type { DeleteCheck } from "../protocol/DeleteCheck";
import type { MadeCheck } from "../protocol/MadeCheck";
import type { MadeSize } from "../protocol/MadeSize";
import type { Session } from "../protocol/Session";
import { type DeleteOptions, messageOf } from "../state/app";
import { Button } from "../ui/Button";
import { count, lostIn, nameOf } from "./losses";
import { Modal } from "./Modal";
import { SizeText } from "./SizeText";
import "./flows.css";

/** A titled box over the dimmed page, with what it asks and its buttons; `class` adds to the box's own. */
export function Dialog(props: {
  title: string;
  class?: string;
  error?: string;
  busy: boolean;
  onClose(): void;
  children: JSX.Element;
  actions: JSX.Element;
}) {
  const titleId = createUniqueId();
  const bodyId = createUniqueId();
  return (
    <Modal class={`dialog ${props.class ?? ""}`} labelledBy={titleId} describedBy={bodyId} busy={props.busy} onClose={props.onClose}>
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

type Losses = { lead: string; names: string[] };

/** Asks before something is removed; stays open with the reason if it fails. */
export function ConfirmDialog(props: {
  title: string;
  /** Its text; a list is one paragraph each. */
  body?: string | string[];
  /** What would be lost, by name, under a line that says so. */
  losses?: Losses | Losses[];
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
      <For each={[props.body ?? []].flat()}>{(text) => <p>{text}</p>}</For>
      <For each={[props.losses ?? []].flat().filter(({ names }) => names.length > 0)}>
        {({ lead, names }) => (
          <>
            <p class="dialog-lead">{lead}</p>
            <ul class="dialog-losses dialog-names">
              <For each={names}>{(name) => <li>{name}</li>}</For>
            </ul>
          </>
        )}
      </For>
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

/** What is open and goes with what is removed: text typed in files, and an app's editor. */
function UnsavedFiles(props: { paths: string[]; editor?: string }) {
  return (
    <>
      <Show when={props.paths.length > 0}>
        <p class="dialog-lead">What you typed in these files is not saved:</p>
        <ul class="dialog-losses dialog-names">
          <For each={props.paths}>{(path) => <li>{path}</li>}</For>
        </ul>
      </Show>
      <Show when={props.editor}>{(name) => <p class="dialog-lead">The {name()} editor is open there. What is not saved in it is lost.</p>}</Show>
    </>
  );
}

export const KEPT = "The folder and its files stay as they are.";

/** A check quicker than this answers before anyone has aimed at the button. */
const AIMED_MS = 300;
/** How long "Delete anyway" takes no click after it replaced another button under the pointer. */
export const REREAD_MS = 600;

/** Whether the button that agrees to a loss has only just replaced the plain one. */
function createReread(wouldLose: () => boolean) {
  const opened = Date.now();
  const [reread, setReread] = createSignal(false);
  createEffect(
    on(wouldLose, (loses) => {
      const swapped = loses && Date.now() - opened >= AIMED_MS;
      setReread(swapped);
      if (!swapped) return;
      const timer = setTimeout(() => setReread(false), REREAD_MS);
      onCleanup(() => clearTimeout(timer));
    }),
  );
  return reread;
}

/**
 * Removing a project: its sessions' temp files go too, so unsaved work in them is named first. As
 * with deleting a session, a press before the check answers agrees to no loss.
 */
export function RemoveProjectDialog(props: {
  name: string;
  check(): Promise<DeleteCheck>;
  /** The files open in its sessions with text that is not saved. */
  unsaved: string[];
  /** The app whose editor is open there and closes with it. */
  editor?: string;
  onRemove(agreed?: string): Promise<void>;
  onClose(): void;
}) {
  const [check, { refetch }] = createResource(() => props.check());
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string>();
  const made = () => (check.state === "ready" ? (check().made ?? []) : []);
  const lost = () => made().filter((one) => one.stays === undefined);
  const staying = () => made().filter((one) => one.stays !== undefined);
  const wouldLose = () => lost().length > 0 || props.unsaved.length > 0 || props.editor !== undefined;
  const reread = createReread(wouldLose);

  async function confirm() {
    setBusy(true);
    setError(undefined);
    try {
      await props.onRemove(lost().length > 0 ? check()?.id : undefined);
      props.onClose();
    } catch (failure) {
      setError(messageOf(failure));
      setBusy(false);
      void refetch();
    }
  }

  return (
    <Dialog
      title={`Remove “${props.name}” from Feresa?`}
      error={error()}
      busy={busy()}
      onClose={props.onClose}
      actions={
        <>
          <Button disabled={busy()} onClick={props.onClose}>
            Cancel
          </Button>
          <span class="dialog-danger">
            <Button disabled={busy() || reread()} onClick={() => void confirm()}>
              {wouldLose() ? "Remove anyway" : "Remove project"}
            </Button>
          </span>
        </>
      }
    >
      <p>Its sessions, their chats and their temp files are removed from Feresa. {KEPT}</p>
      <UnsavedFiles paths={props.unsaved} editor={props.editor} />
      <Show when={lost().length > 0}>
        <p class="dialog-made-label">In those temp files, saved nowhere else:</p>
        <ul class="dialog-made">
          <For each={lost()}>
            {(one) => (
              <li title={one.path}>
                <span class="dialog-made-name">{nameOf(one.path)}</span>
                <span class="dialog-made-lost">{lostIn(one)}</span>
              </li>
            )}
          </For>
        </ul>
      </Show>
      <Show when={staying().length > 0}>
        <p class="dialog-made-label">Not removed:</p>
        <ul class="dialog-made">
          <For each={staying()}>
            {(one) => (
              <li>
                <span class="dialog-made-name">
                  {one.path}
                  <span class="dialog-made-stays"> stays: {one.stays}</span>
                </span>
              </li>
            )}
          </For>
        </ul>
      </Show>
    </Dialog>
  );
}

/**
 * Deleting a session: says what goes with it and what would be lost. The temp files have their row
 * from the start and also when there are none, so the buttons do not move under the pointer.
 */
export function DeleteSessionDialog(props: {
  session: Session;
  /** The other device it runs on. */
  device?: string;
  /** Something of it is left here too, from before it moved there. */
  leftHere?: boolean;
  check(): Promise<DeleteCheck>;
  /** Of what the session made. */
  sizes(): Promise<MadeSize[]>;
  /** The files open in it with text that is not saved. */
  unsaved: string[];
  /** The app whose editor is open there and closes with it. */
  editor?: string;
  onDelete(options: DeleteOptions): void;
  onClose(): void;
}) {
  const [check, { refetch }] = createResource(() => props.check());
  const [deleteBranch, setDeleteBranch] = createSignal(true);
  const tickId = createUniqueId();
  const ownWorktree = () => props.session.worktree?.made_by_feresa === true;
  const made = () => (check.state === "ready" ? (check().made ?? []) : []);
  // Only a hint beside each folder, so failing to count them holds nothing up.
  const [sizes, { refetch: recount }] = createResource(() => props.sizes().catch(() => []));
  const checking = () => check.state !== "ready" && check.state !== "errored";
  const counting = () => checking() || (sizes.loading && made().some((one) => one.stays === undefined));
  /** Undefined while it is being counted. */
  const sizeOf = (path: string) =>
    sizes.loading ? undefined : shownSize(sizes()?.find((one) => one.path === path)?.bytes) || "Unknown";
  const temp = () => made().find((one) => one.kind === "temp");
  const tempSize = () => {
    if (checking()) return undefined;
    if (unchecked()) return "Unknown";
    return temp() === undefined ? "None" : sizeOf(temp()!.path);
  };
  const worktree = () => (check.state === "ready" ? check().worktree : undefined);
  const unreadable = () => (check.state === "ready" ? check().unreadable : undefined);
  /** The check itself did not get through, so nothing is known to agree to. */
  const unchecked = () => check.state === "errored";
  const unknown = () => unchecked() || unreadable() !== undefined;
  /** Empty when there is none left to delete. */
  const branch = () =>
    check.state === "ready" ? (check().worktree?.branch ?? "") : ownWorktree() ? props.session.worktree!.branch : "";
  // The tick stays set when the branch turns out to be the owner's.
  const deletesBranch = () => deleteBranch() && !unknown() && !worktree()?.branch_kept && branch() !== "";
  const wouldLose = () => {
    if (props.unsaved.length > 0 || props.editor !== undefined) return true;
    if (unreadable() !== undefined || made().some((one) => lostIn(one) !== "")) return true;
    const w = worktree();
    if (w === undefined) return false;
    return w.uncommitted > 0 || w.unbranched > 0 || (deletesBranch() && (!w.merged || w.unpushed > 0));
  };
  const failed = () => (check.state === "errored" ? messageOf(check.error) : unreadable());

  const reread = createReread(wouldLose);

  function confirm() {
    props.onDelete({
      deleteBranch: deletesBranch(),
      force: unreadable() !== undefined,
      agreed: wouldLose() && check.state === "ready" ? check().id : undefined,
    });
    props.onClose();
  }

  return (
    <Dialog
      title={`Delete “${props.session.title}”${props.device === undefined ? "" : ` on ${props.device}`}?`}
      error={failed()}
      busy={false}
      onClose={props.onClose}
      actions={
        <>
          <Button onClick={props.onClose}>Cancel</Button>
          <span class="dialog-danger">
            <Show
              when={!unchecked()}
              fallback={
                <Button
                  onClick={() => {
                    void refetch();
                    void recount();
                  }}
                >
                  Check again
                </Button>
              }
            >
              <Button disabled={counting() || reread()} onClick={confirm}>
                {wouldLose() ? "Delete anyway" : "Delete session"}
              </Button>
            </Show>
          </span>
        </>
      }
    >
      <Show when={props.device}>
        {(device) => (
          <p>
            {`It runs on ${device()} and is deleted there.`}
            {props.leftHere ? " What is left of it on this device goes too." : ""}
          </p>
        )}
      </Show>
      <Show
        when={check.state === "ready" && check().shared}
        fallback={
          <p>
            {ownWorktree()
              ? "Its chats and its worktree folder are removed."
              : `Its chats are removed from Feresa. ${KEPT}`}
          </p>
        }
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
      <UnsavedFiles paths={props.unsaved} editor={props.editor} />
      <p class="dialog-made-label">Also removed, as the session made them:</p>
      <ul class="dialog-made">
        <MadeRow name="Temp files" size={tempSize()} made={temp()} />
        <For each={made().filter((one) => one.kind !== "temp")}>
          {(one) => <MadeRow name={nameOf(one.path)} size={sizeOf(one.path)} made={one} />}
        </For>
      </ul>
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
              onChange={(event) => setDeleteBranch(event.currentTarget.checked)}
            />
            Also delete branch {branch()}
          </label>
        </Show>
      </Show>
    </Dialog>
  );
}

function MadeRow(props: { name: string; size?: string; made?: MadeCheck }) {
  return (
    <li title={props.made?.path}>
      <span class="dialog-made-name">
        {props.name}
        <Show when={props.made?.stays}>{(why) => <span class="dialog-made-stays"> stays: {why()}</span>}</Show>
      </span>
      <Show when={props.made?.stays === undefined}>
        <SizeText text={props.size} />
      </Show>
      <Show when={props.made && lostIn(props.made)}>{(lost) => <span class="dialog-made-lost">{lost()}</span>}</Show>
    </li>
  );
}
