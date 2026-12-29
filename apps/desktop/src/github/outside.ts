import { createSignal, untrack } from "solid-js";
import { type Connection, RpcFailure } from "../client/connection";
import type { OutsideChoice } from "../protocol/OutsideChoice";
import type { OutsideOpinion } from "../protocol/OutsideOpinion";
import type { OutsideTextParams } from "../protocol/OutsideTextParams";
import { messageOf } from "../state/app";

/** Where a question to Claude about one text stands. */
export type Asked = { going: boolean; opinion?: OutsideOpinion; problem?: string };

const keyOf = (text: OutsideTextParams) => [text.project_id, text.kind, text.number, text.id].join("\n");

/**
 * What the owner says about texts by outsiders, which agents cannot read until they are allowed. It is
 * the store's rather than the page's, as Claude can still be reading when the page is opened again.
 */
export function createOutside(
  conn: Connection,
  read: {
    /** What agents may read of the item changed; `wide` when that goes for other items too. */
    marks(text: OutsideTextParams, wide: boolean): Promise<void>;
    /** The text is another one by now. */
    again(text: OutsideTextParams): void;
  },
) {
  const [all, setAll] = createSignal<Readonly<Record<string, Asked & { print: string }>>>({});

  async function about<T>(text: OutsideTextParams, ask: () => Promise<T>): Promise<T> {
    try {
      return await ask();
    } catch (error) {
      if (error instanceof RpcFailure && error.code === "conflict") read.again(text);
      throw error;
    }
  }

  return {
    asked(text: OutsideTextParams): Asked | undefined {
      const asked = all()[keyOf(text)];
      // What Claude said of the words before an edit says nothing about these.
      return asked === undefined || asked.print === text.print ? asked : { ...asked, opinion: undefined };
    },
    async allow(text: OutsideTextParams, choice: OutsideChoice, wide: boolean) {
      await about(text, () => conn.request("github.outside_allow", { text, choice }));
      await read.marks(text, wide);
    },
    async ask(text: OutsideTextParams) {
      const key = keyOf(text);
      const before = untrack(all)[key];
      if (before?.going) return;
      const put = (asked: Asked) => setAll((now) => ({ ...now, [key]: { ...asked, print: text.print } }));
      const opinion = before?.print === text.print ? before.opinion : undefined;
      put({ going: true, opinion });
      try {
        put({ going: false, opinion: await about(text, () => conn.request("github.outside_ask", text)) });
      } catch (error) {
        put({ going: false, opinion, problem: messageOf(error) });
      }
    },
  };
}
