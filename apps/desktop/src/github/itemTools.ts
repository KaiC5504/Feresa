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

/** What the parts of an open item's page do to it, and what the owner is typing on it. */
export function createItemTools(props: { store: GithubStore; projectId: string; kind: GithubKind; number: number; frozen?: boolean }) {
  const { written } = props.store;
  const key = itemKey(props.projectId, props.number);
  const [deleting, setDeleting] = createSignal<string>();
  let reply: FieldHandle | undefined;
  let begun: string | undefined;

  const change = (what: GithubChange) => props.store.change(props.projectId, props.kind, props.number, what);
  const changeOf = (id: string, was: string, text: string): GithubChange => {
    if (id === TITLE) return { type: "title", title: text.trim() };
    if (id === BODY) return { type: "body", was, body: text };
    return { type: "edit_comment", id, was, body: text };
  };

  return {
    change,
    /** Nothing can be changed now. */
    frozen: () => props.frozen === true,

    reply: () => written.reply(key),
    setReply: (text: string) => written.setReply(key, text),
    onReplyField: (field: FieldHandle) => (reply = field),
    quote(text: string) {
      const before = written.reply(key);
      const gap = before === "" || before.endsWith("\n\n") ? "" : before.endsWith("\n") ? "\n" : "\n\n";
      const quoted = text.trim().split(/\r?\n/).map((line) => (line === "" ? ">" : `> ${line}`));
      written.setReply(key, `${before}${gap}${quoted.join("\n")}\n\n`);
      reply?.focus();
    },

    editing: (id: string) => written.edit(key, id),
    edits: () => written.edits(key),
    beginEdit(id: string, was: string) {
      begun = id;
      written.begin(key, id, was);
    },
    /** Whether the editor was opened just now, rather than found open on coming back to the page. */
    takesFocus: (id: string) => begun === id && ((begun = undefined), true),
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
