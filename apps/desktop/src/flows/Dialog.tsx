import { createEffect, createResource, createSignal, createUniqueId, For, type JSX, on, onCleanup, Show } from "solid-js";
import { shownSize } from "../picker/listing";
import type { DeleteCheck } from "../protocol/DeleteCheck";
import type { MadeCheck } from "../protocol/MadeCheck";
import type { MadeSize } from "../protocol/MadeSize";
import type { Session } from "../protocol/Session";
import { type DeleteOptions, messageOf } from "../state/app";
import { createAsk } from "../state/ask";
import { Alert } from "../ui/Alert";
import { Button } from "../ui/Button";
import { count, type Losing, losingIn, lossesOf, lostIn, lostWithBranch, nameOf, ownBranchIn } from "./losses";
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
  /** The words on a first button that only closes it. */
  cancel?: string;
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
      <Alert class="flow-error" text={props.error} />
      <div class="dialog-actions">
        <Show when={props.cancel}>
          {(words) => (
            <Button disabled={props.busy} onClick={props.onClose}>
              {words()}
            </Button>
          )}
        </Show>
        {props.actions}
      </div>
    </Modal>
  );
}

type Losses = { lead: string; names: string[] };

/** What would be lost, by name, under a line that says so. */
function Lost(props: Losses) {
  return (
    <Show when={props.names.length > 0}>
      <p class="dialog-lead">{props.lead}</p>
      <ul class="dialog-losses dialog-names">
        <For each={props.names}>{(name) => <li>{name}</li>}</For>
      </ul>
    </Show>
  );
}

/** Asks before something is removed; stays open with the reason if it fails. */
export function ConfirmDialog(props: {
  title: string;
  /** Its text; a list is one paragraph each. */
  body?: string | string[];
  losses?: Losses | Losses[];
  children?: JSX.Element;
  action: string;
  /** Its button takes no click yet. */
  held?: boolean;
  cancel?: string;
  onConfirm(): Promise<void>;
  onFailed?(): void;
  onClose(): void;
  /** A second way forward beside the action, such as doing it later. */
  secondary?: { label: string; onClick(): void };
}) {
  const { busy, problem, run } = createAsk({ done: () => props.onClose(), failed: () => props.onFailed?.() });
  return (
    <Dialog
      title={props.title}
      error={problem()}
      busy={busy()}
      onClose={props.onClose}
      cancel={props.cancel ?? "Cancel"}
      actions={
        <>
          <Show when={props.secondary}>
            {(secondary) => (
              <Button disabled={busy()} onClick={() => secondary().onClick()}>
                {secondary().label}
              </Button>
            )}
          </Show>
          <span class="dialog-danger">
            <Button disabled={busy() || props.held} onClick={() => void run(() => props.onConfirm())}>
              {props.action}
            </Button>
          </span>
        </>
      }
    >
      <For each={[props.body ?? []].flat()}>{(text) => <p>{text}</p>}</For>
      <For each={[props.losses ?? []].flat()}>{(losses) => <Lost {...losses} />}</For>
      {props.children}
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
  const { busy, problem, run } = createAsk({ done: () => props.onClose() });
  const inputId = createUniqueId();
  const clean = () => value().trim();
  const save = () => {
    if (clean() !== "" && !busy()) void run(() => props.onRename(clean()));
  };

  return (
    <Dialog
      title={props.heading ?? "Rename session"}
      error={problem()}
      busy={busy()}
      onClose={props.onClose}
      cancel="Cancel"
      actions={
        <Button kind="primary" disabled={busy() || clean() === ""} onClick={save}>
          Rename
        </Button>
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
          if (event.key === "Enter") save();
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
      <Lost lead="What you typed in these files is not saved:" names={props.paths} />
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

/** Folders, and a branch, with unsaved work that goes with them, under a line that says so. */
function LosingFolders(props: { label: string; folders: Losing[]; branch?: { name: string; lost: string } }) {
  return (
    <Show when={props.folders.length > 0 || props.branch}>
      <p class="dialog-made-label">{props.label}</p>
      <ul class="dialog-made">
        <For each={props.folders}>
          {(one) => (
            <li title={one.path}>
              <span class="dialog-made-name">
                {nameOf(one.path)}
                {one.what && `, ${one.what}`}
              </span>
              <span class="dialog-made-lost">{lostIn(one)}</span>
            </li>
          )}
        </For>
        <Show when={props.branch}>
          {(branch) => (
            <li>
              <span class="dialog-made-name">Branch {branch().name}</span>
              <span class="dialog-made-lost">{branch().lost}</span>
            </li>
          )}
        </Show>
      </ul>
    </Show>
  );
}

/** Folders that are not removed, each with the reason. */
function StayingFolders(props: { label: string; folders: MadeCheck[] }) {
  return (
    <Show when={props.folders.length > 0}>
      <p class="dialog-made-label">{props.label}</p>
      <ul class="dialog-made">
        <For each={props.folders}>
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
  );
}

/** The merges that deleting would call off, and what still follows one. */
function landingLosses(check?: DeleteCheck): string[] {
  const merging = (check?.merging ?? []).map(
    (pull) => `Pull request #${pull} is not merged yet, and Feresa will not merge it any more`,
  );
  return check?.after_merge ? [...merging, "What runs after a merge has not ended, and no Claude could fix a failure"] : merging;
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
  const made = () => (check.state === "ready" ? (check().made ?? []) : []);
  const lost = () => made().filter((one) => one.stays === undefined);
  const staying = () => made().filter((one) => one.stays !== undefined);
  const landing = () => landingLosses(check.state === "ready" ? check() : undefined);
  const agrees = () => lost().length > 0 || landing().length > 0;
  const wouldLose = () => agrees() || props.unsaved.length > 0 || props.editor !== undefined;
  const reread = createReread(wouldLose);

  return (
    <ConfirmDialog
      title={`Remove “${props.name}” from Feresa?`}
      body={`Its sessions, their chats and their temp files are removed from Feresa. ${KEPT}`}
      action={wouldLose() ? "Remove anyway" : "Remove project"}
      held={reread()}
      onConfirm={() => props.onRemove(agrees() ? check()?.id : undefined)}
      onFailed={() => void refetch()}
      onClose={props.onClose}
    >
      <Losses of={landing()} />
      <UnsavedFiles paths={props.unsaved} editor={props.editor} />
      <LosingFolders label="In those temp files, saved nowhere else:" folders={lost()} />
      <StayingFolders label="Not removed:" folders={staying()} />
    </ConfirmDialog>
  );
}

/**
 * Deleting a session: says what goes with it and what would be lost. The temp files have their row
 * from the start and also when there are none, so the buttons do not move under the pointer.
 */
export function DeleteSessionDialog(props: {
  session: Session;
  /** It belongs to no project, so its folder is its own. */
  chat?: boolean;
  /** The other device it runs on. */
  device?: string;
  /** Checks what is left of it here from before it moved there, when something is. */
  checkHere?(): Promise<DeleteCheck | undefined>;
  /** The branch Feresa made for it here, when it did. */
  branchHere?: string;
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
  const [check, { refetch }] = createResource(async () => {
    const checkHere = props.checkHere?.().catch((error: unknown) => {
      throw new Error(`On this device: ${messageOf(error)}`, { cause: error });
    });
    const [there, here] = await Promise.all([props.check(), checkHere]);
    return { ...there, here };
  });
  const [deleteBranch, setDeleteBranch] = createSignal(true);
  const tickId = createUniqueId();
  const ownWorktree = () => props.session.worktree?.made_by_feresa === true;
  /** What the check found, once it has. */
  const found = () => (check.state === "ready" ? check() : undefined);
  const made = () => found()?.made ?? [];
  const here = () => found()?.here;
  const losingHere = () => losingIn(here() ?? {});
  const stayingHere = () => (here()?.made ?? []).filter((one) => one.stays !== undefined);
  /** This session's own branch on this device, which the tick covers too. */
  const branchHere = () => ownBranchIn(here() ?? {});
  const deletedHere = () => (deleteBranch() ? branchHere() : undefined);
  const commitsHere = () => {
    const lost = deletedHere() === undefined ? "" : lostWithBranch(here()!);
    return lost === "" ? undefined : { name: deletedHere()!.branch, lost };
  };
  const unmergedHere = () => deletedHere()?.merged === false;
  /** Lost here besides files and commits. */
  const othersHere = () => [
    ...landingLosses(here()),
    unmergedHere() && commitsHere() === undefined && `Branch ${deletedHere()!.branch} on this device not merged`,
  ].filter(Boolean);
  const losesHere = () =>
    losingHere().length > 0 || commitsHere() !== undefined || othersHere().length > 0 || here()?.unreadable !== undefined;
  const branchStaysHere = () => {
    const checked = here();
    if (checked === undefined) return undefined;
    if (props.branchHere !== undefined) {
      if (checked.unreadable !== undefined) return `Branch ${props.branchHere} stays on this device: Git could not read its worktree.`;
      if (checked.shared) return `Branch ${props.branchHere} and its worktree folder stay on this device: another session works there.`;
    }
    const kept = checked.worktree;
    return kept?.branch_kept && kept.branch !== "" ? `Branch ${kept.branch} stays on this device: it was yours before this session.` : undefined;
  };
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
  const worktree = () => found()?.worktree;
  const unreadable = () => found()?.unreadable;
  /** The check itself did not get through, so nothing is known to agree to. */
  const unchecked = () => check.state === "errored";
  const unknown = () => unchecked() || unreadable() !== undefined;
  /** Empty when there is none left to delete. */
  const branch = () => (found() !== undefined ? worktree()?.branch : ownWorktree() && props.session.worktree!.branch) || "";
  // The tick stays set when the branch turns out to be the owner's.
  const canDeleteBranch = () => !unknown() && !worktree()?.branch_kept && branch() !== "";
  const deletesBranch = () => deleteBranch() && canDeleteBranch();
  const ticked = () => {
    const local = branchHere()?.branch;
    if (!canDeleteBranch()) return `${local} on this device`;
    if (local === undefined) return branch();
    return local === branch() ? `${local}, on this device too` : `${branch()}, and ${local} on this device`;
  };
  const wouldLose = () => {
    if (props.unsaved.length > 0 || props.editor !== undefined || losesHere()) return true;
    if (landingLosses(found()).length > 0) return true;
    if (unreadable() !== undefined || made().some((one) => lostIn(one) !== "")) return true;
    const w = worktree();
    if (w === undefined) return false;
    return w.uncommitted > 0 || w.unbranched > 0 || (deletesBranch() && (!w.merged || w.unpushed > 0));
  };
  const failed = () => {
    if (check.state === "errored") return messageOf(check.error);
    const unreadableHere = here()?.unreadable;
    return [unreadable(), unreadableHere && `On this device: ${unreadableHere}`].filter(Boolean).join("\n") || undefined;
  };
  /** What goes with the session's own worktree and branch. */
  const losses = () => {
    const landing = landingLosses(found());
    const w = worktree();
    if (w === undefined) return landing;
    return [
      ...landing,
      ...lossesOf(w),
      w.unpushed > 0 && count(w.unpushed, "commit not pushed", "commits not pushed"),
      deletesBranch() && !w.merged && `Branch ${w.branch} not merged`,
    ].filter(Boolean);
  };

  const reread = createReread(wouldLose);

  function confirm() {
    props.onDelete({
      deleteBranch: deletesBranch(),
      force: unreadable() !== undefined,
      agreed: wouldLose() ? found()?.id : undefined,
      here: here() && {
        deleteBranch: deletedHere() !== undefined,
        force: here()!.unreadable !== undefined || undefined,
        agreed: losesHere() ? here()!.id : undefined,
      },
    });
    props.onClose();
  }

  return (
    <Dialog
      title={`Delete “${props.session.title}”${props.device === undefined ? "" : ` on ${props.device}`}?`}
      error={failed()}
      busy={false}
      onClose={props.onClose}
      cancel="Cancel"
      actions={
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
      }
    >
      <Show when={props.device}>
        {(device) => (
          <p>
            {`It runs on ${device()} and is deleted there.`}
            {props.checkHere ? " What is left of it on this device goes too." : ""}
          </p>
        )}
      </Show>
      <Show
        when={found()?.shared}
        fallback={
          <p>
            {ownWorktree()
              ? "Its chats and its worktree folder are removed."
              : props.chat
              ? "Its chats and its own folder are removed."
              : `Its chats are removed from Feresa. ${KEPT}`}
          </p>
        }
      >
        <p>Its chats are removed. Its worktree folder stays: another session works in it.</p>
      </Show>
      <Show when={losses().length > 0}>
        <Show when={props.checkHere && props.device}>{(device) => <p class="dialog-lead">Lost on {device()}:</p>}</Show>
        <Losses of={losses()} />
      </Show>
      <UnsavedFiles paths={props.unsaved} editor={props.editor} />
      <p class="dialog-made-label">
        Also removed{props.checkHere && props.device ? ` on ${props.device}` : ""}, as the session made them:
      </p>
      <ul class="dialog-made">
        <MadeRow name="Temp files" size={tempSize()} made={temp()} />
        <For each={made().filter((one) => one.kind !== "temp")}>
          {(one) => <MadeRow name={one.kind === "chat" ? "This chat's files" : nameOf(one.path)} size={sizeOf(one.path)} made={one} />}
        </For>
      </ul>
      <Losses of={othersHere()} />
      <LosingFolders label="Lost on this device, saved nowhere else:" folders={losingHere()} branch={commitsHere()} />
      <StayingFolders label="Not removed on this device:" folders={stayingHere()} />
      <Show when={!unknown() && worktree()?.branch_kept && branch() !== ""}>
        <p>
          Branch {branch()} stays{here() && props.device ? ` on ${props.device}` : ""}: it was yours before this session.
        </p>
      </Show>
      <Show when={branchStaysHere()}>{(why) => <p>{why()}</p>}</Show>
      <Show when={canDeleteBranch() || branchHere()}>
        <label class="dialog-tick ui-row" for={tickId}>
          <input
            id={tickId}
            type="checkbox"
            checked={deleteBranch()}
            onChange={(event) => setDeleteBranch(event.currentTarget.checked)}
          />
          Also delete branch {ticked()}
        </label>
      </Show>
    </Dialog>
  );
}

function Losses(props: { of: (string | false)[] }) {
  return (
    <Show when={props.of.length > 0}>
      <ul class="dialog-losses">
        <For each={props.of}>{(loss) => <li>{loss}</li>}</For>
      </ul>
    </Show>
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
