import { createSignal } from "solid-js";
import { without } from "../state/collections";

/** A text being edited, from `was` to `text`. */
export type Editing = {
  was: string;
  text: string;
  saving?: boolean;
  /** Why it was not saved. */
  problem?: string;
  /** It was not saved as somebody changed the text since the edit began. */
  overtaken?: boolean;
};

/** The comment not posted yet, whether it is on its way, and why it was not posted. */
type Reply = { reply: string; sending?: boolean; problem?: string };
type Written = Reply & { edits: Readonly<Record<string, Editing | undefined>> };
const NOTHING: Written = { reply: "", edits: {} };

/**
 * What the owner typed on each item and has not sent or saved: the comment, and the texts being edited
 * by their id. It stays while the item is read again, and while the page shows something else.
 */
export function createWritten() {
  const [all, setAll] = createSignal<Readonly<Record<string, Written>>>({});
  const of = (item: string) => all()[item] ?? NOTHING;
  const put = (item: string, part: Partial<Written>) => setAll((now) => ({ ...now, [item]: { ...(now[item] ?? NOTHING), ...part } }));
  return {
    reply: (item: string): Reply => of(item),
    setReply: (item: string, part: Partial<Reply>) => put(item, part),
    edits: (item: string) => of(item).edits,
    edit: (item: string, id: string): Editing | undefined => of(item).edits[id],
    begin: (item: string, id: string, was: string) => put(item, { edits: { ...of(item).edits, [id]: { was, text: was } } }),
    change(item: string, id: string, part: Partial<Editing>) {
      const now = of(item).edits[id];
      if (now !== undefined) put(item, { edits: { ...of(item).edits, [id]: { ...now, ...part } } });
    },
    end: (item: string, id: string) => put(item, { edits: without(of(item).edits, id) }),
    forget: (item: string) => setAll(({ [item]: _, ...rest }) => rest),
  };
}
