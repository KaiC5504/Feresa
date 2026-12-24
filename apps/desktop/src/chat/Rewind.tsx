import { createResource, createSignal, createUniqueId, For, Show } from "solid-js";
import { Portal } from "solid-js/web";
import { Dialog } from "../flows/Dialog";
import { count } from "../flows/losses";
import type { RewindFile } from "../protocol/RewindFile";
import { messageOf } from "../state/app";
import { Button } from "../ui/Button";
import { chatDraftKey, returnDraft } from "./drafts";
import { ChatIcon } from "./icons";
import "./Rewind.css";
import { asDraft } from "./queueEdit";
import type { ThreadStore } from "./threadStore";

/** The text each rewind of this window put in the message box, which its Undo takes out again. */
const putBack = new Map<string, string>();

async function rewind(store: ThreadStore, threadId: string, itemId: string, files: RewindFile[] | undefined) {
  const body = store.item(itemId)().body;
  if (body.type !== "user_message") return;
  // Once the message has left the chat its pictures cannot be asked for.
  const draft = await asDraft(store, body);
  const losing = (files ?? []).filter((file) => file.own).map((file) => file.path);
  await store.rewind(itemId, files !== undefined, losing);
  putBack.set(threadId, draft.text);
  returnDraft(chatDraftKey(threadId), draft);
}

/** Under one of the owner's messages: takes the chat back to before it. */
export function RewindTool(props: { store: ThreadStore; threadId: string; itemId: string }) {
  const [asking, setAsking] = createSignal(false);
  return (
    <>
      <button type="button" class="message-tool" onClick={() => setAsking(true)}>
        <ChatIcon name="back" />
        Rewind
      </button>
      <Show when={asking()}>
        <Portal>
          <RewindDialog {...props} onClose={() => setAsking(false)} />
        </Portal>
      </Show>
    </>
  );
}

function RewindDialog(props: { store: ThreadStore; threadId: string; itemId: string; onClose(): void }) {
  const [check, { refetch }] = createResource(() => props.store.rewindCheck(props.itemId));
  const [withFiles, setWithFiles] = createSignal(true);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string>();
  const group = createUniqueId();
  const found = () => (check.state === "ready" ? check().files : undefined);
  const changes = () => {
    const files = found();
    return files?.type === "ready" ? files.changes : [];
  };
  const why = () => {
    const files = found();
    if (files?.type === "stay") return files.reason;
    return files !== undefined && changes().length === 0 ? "No files have changed since this message." : undefined;
  };
  const own = () => changes().filter((file) => file.own);
  const taking = () => withFiles() && changes().length > 0;

  async function confirm() {
    setBusy(true);
    setError(undefined);
    try {
      await rewind(props.store, props.threadId, props.itemId, taking() ? changes() : undefined);
      props.onClose();
      focusBox();
    } catch (failure) {
      setError(messageOf(failure));
      setBusy(false);
      void refetch();
    }
  }

  return (
    <Dialog
      title="Rewind to before this message?"
      error={error() ?? (check.state === "errored" ? messageOf(check.error) : undefined)}
      busy={busy()}
      onClose={props.onClose}
      actions={
        <>
          <Button disabled={busy()} onClick={props.onClose}>
            Cancel
          </Button>
          <Button kind="primary" disabled={busy() || found() === undefined} onClick={() => void confirm()}>
            {taking() ? "Rewind chat and files" : "Rewind chat"}
          </Button>
        </>
      }
    >
      <p>It goes back to the message box, and everything after it leaves the chat. You can undo this until you send.</p>
      <Show when={check.loading && found() === undefined}>
        <p class="rewind-why">Looking at which files changed…</p>
      </Show>
      <Show when={why()}>{(text) => <p class="rewind-why">{text()}</p>}</Show>
      <Show when={changes().length > 0}>
        <div class="rewind-choices" role="radiogroup" aria-label="What goes back">
          <label class="rewind-choice">
            <input
              type="radio"
              name={group}
              checked={!withFiles()}
              disabled={busy()}
              onChange={() => setWithFiles(false)}
            />
            <span>
              Conversation only
              <small>The files stay as they are now.</small>
            </span>
          </label>
          <label class="rewind-choice">
            <input
              type="radio"
              name={group}
              checked={withFiles()}
              disabled={busy()}
              onChange={() => setWithFiles(true)}
            />
            <span>
              Conversation and files
              <small>
                {count(changes().length, "file goes", "files go")} back to how {changes().length === 1 ? "it was" : "they were"}{" "}
                before this message.
              </small>
            </span>
          </label>
        </div>
        <Show when={withFiles()}>
          <ul class="rewind-files">
            <For each={changes()}>
              {(file) => (
                <li title={file.path}>
                  <span class="rewind-path">{file.path}</span>
                  <span>{file.removed ? "removed, it is new" : "goes back"}</span>
                </li>
              )}
            </For>
          </ul>
          <Show when={own().length > 0}>
            <p class="rewind-lost">
              {own().length === 1 ? "Also changed outside this chat, which would be lost: " : "Also changed outside this chat, all of which would be lost: "}
              {own()
                .map((file) => file.path)
                .join(", ")}
            </p>
          </Show>
          <p>Commits, pushes, files git ignores and anything outside this folder stay.</p>
        </Show>
      </Show>
    </Dialog>
  );
}

/** The message is there now, ready to be changed. */
function focusBox() {
  queueMicrotask(() => {
    const box = document.querySelector<HTMLTextAreaElement>(".chat-view:not([inert]) .composer-input");
    box?.focus({ preventScroll: true });
    box?.setSelectionRange(box.value.length, box.value.length);
  });
}

/** On top of the message box after a rewind, until the next message is sent. */
export function RewoundStrip(props: { store: ThreadStore; threadId: string }) {
  const [busy, setBusy] = createSignal(false);
  const [problem, setProblem] = createSignal<string>();
  const says = (messages: number, files: number) =>
    `Rewound ${count(messages, "message", "messages")}${files === 0 ? "" : `, ${count(files, "file", "files")} put back`}`;

  async function undo() {
    setBusy(true);
    setProblem(undefined);
    try {
      await props.store.rewindUndo();
      const text = putBack.get(props.threadId);
      putBack.delete(props.threadId);
      if (text !== undefined) returnDraft(chatDraftKey(props.threadId), { text: "", images: [], files: [], over: text });
    } catch (failure) {
      setProblem(messageOf(failure));
    } finally {
      setBusy(false);
    }
  }

  return (
    <Show when={props.store.phase() === "ready" && props.store.meta().rewound}>
      {(rewound) => (
        <div class="rewound-place">
          <div class="rewound" role="status">
            <span class="rewound-says">{says(rewound().messages, rewound().files)}</span>
            <Show when={problem()}>{(text) => <span class="notice-error">{text()}</span>}</Show>
            <Button size="sm" disabled={busy()} onClick={() => void undo()}>
              Undo
            </Button>
          </div>
        </div>
      )}
    </Show>
  );
}
