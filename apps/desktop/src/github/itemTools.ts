import { createSignal } from "solid-js";
import { RpcFailure } from "../client/connection";
import type { GithubChange } from "../protocol/GithubChange";
import type { GithubKind } from "../protocol/GithubKind";
import { messageOf } from "../state/app";
import type { FieldHandle } from "./MarkdownField";
import { type GithubStore, itemKey } from "./store";

/** The ids of the item's own two texts; every other text has its comment's or review's. */
export const TITLE = "title";
export const BODY = "body";

/** A button's own change under way, or why it was not made. */
export function createAsk() {
  const [busy, setBusy] = createSignal(false);
  const [problem, setProblem] = createSignal<string>();
  return {
    busy,
    problem,
    async run(work: () => Promise<unknown>) {
      setBusy(true);
      setProblem();
      try {
        await work();
      } catch (error) {
        setProblem(messageOf(error));
      } finally {
        setBusy(false);
      }
    },
  };
}

/** Gives the focus to `button` when what had it is gone, and leaves it with whatever the owner went to since. */
export function focusIfLost(button?: HTMLElement) {
  if (document.activeElement === null || document.activeElement === document.body) button?.focus();
}

/** What the parts of an open item's page do to it, and what the owner is typing on it. */
export function createItemTools(props: { store: GithubStore; projectId: string; kind: GithubKind; number: number; frozen?: boolean }) {
  const { written } = props.store;
  const key = itemKey(props.projectId, props.number);
  const [deleting, setDeleting] = createSignal<string>();
  let reply: FieldHandle | undefined;
  let begun: string | undefined;
  const fields = new Map<string, { focus(): void }>();

  const change = (what: GithubChange) => props.store.change(props.projectId, props.kind, props.number, what);
  const changeOf = (id: string, was: string, text: string): GithubChange => {
    if (id === TITLE) return { type: "title", was, title: text.trim() };
    if (id === BODY) return { type: "body", was, body: text };
    return { type: "edit_comment", id, was, body: text };
  };

  return {
    change,
    /** Nothing can be changed now. */
    frozen: () => props.frozen === true,

    reply: () => written.reply(key),
    setReply: (reply: string) => written.setReply(key, { reply }),
    async sendReply() {
      const { reply: sent, sending } = written.reply(key);
      if (sending || sent.trim() === "") return;
      written.setReply(key, { sending: true, problem: undefined });
      try {
        await props.store.comment(props.projectId, props.kind, props.number, sent);
        if (written.reply(key).reply === sent) written.setReply(key, { reply: "" });
      } catch (error) {
        written.setReply(key, { problem: messageOf(error) });
      } finally {
        written.setReply(key, { sending: false });
      }
    },
    onReplyField: (field: FieldHandle) => (reply = field),
    quote(text: string) {
      const before = written.reply(key).reply;
      const gap = before === "" || before.endsWith("\n\n") ? "" : before.endsWith("\n") ? "\n" : "\n\n";
      const quoted = text.trim().split(/\r?\n/).map((line) => (line === "" ? ">" : `> ${line}`));
      written.setReply(key, { reply: `${before}${gap}${quoted.join("\n")}\n\n` });
      reply?.focus();
    },

    editing: (id: string) => written.edit(key, id),
    edits: () => written.edits(key),
    /** Opens the editor of a text; one that is open already keeps what is typed in it. */
    beginEdit(id: string, was: string) {
      if (written.edit(key, id) !== undefined) return fields.get(id)?.focus();
      begun = id;
      written.begin(key, id, was);
    },
    /** An editor's field is there. It takes the focus unless it was found open on coming back to the page. */
    onField(id: string, field: { focus(): void }) {
      fields.set(id, field);
      if (begun !== id) return;
      begun = undefined;
      field.focus();
    },
    /** Whether a save would change the text, which says `now` by now. */
    isChanged(id: string, now: string) {
      const edit = written.edit(key, id);
      if (edit === undefined) return false;
      return (id === TITLE ? edit.text.trim() : edit.text) !== (edit.overtaken ? now : edit.was);
    },
    type: (id: string, text: string) => written.change(key, id, { text }),
    endEdit: (id: string) => written.end(key, id),
    /** `now` is what the text says by now, which a save after somebody else's change goes over. */
    async save(id: string, now: string): Promise<boolean> {
      const edit = written.edit(key, id);
      if (edit === undefined || edit.saving) return false;
      const was = edit.overtaken ? now : edit.was;
      written.change(key, id, { was, saving: true, problem: undefined, overtaken: false });
      try {
        await change(changeOf(id, was, edit.text));
        written.end(key, id);
        return true;
      } catch (error) {
        written.change(key, id, { saving: false, problem: messageOf(error), overtaken: error instanceof RpcFailure && error.code === "conflict" });
        return false;
      }
    },

    /** The comment the owner is asked about before it is deleted. */
    deleting,
    askDelete: setDeleting,
  };
}

export type ItemTools = ReturnType<typeof createItemTools>;
