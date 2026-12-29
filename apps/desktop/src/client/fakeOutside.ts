import type { GithubItem } from "../github/applied";
import type { GithubAround } from "../protocol/GithubAround";
import type { GithubKind } from "../protocol/GithubKind";
import type { Methods } from "../protocol/methods";
import type { Outside } from "../protocol/Outside";
import type { OutsideRow } from "../protocol/OutsideRow";
import type { OutsideTextParams } from "../protocol/OutsideTextParams";
import { RpcFailure } from "./connection";

type Text = { id: string; author: string; around: GithubAround };

/** Every text of an item; the description's id is `body`. */
function textsOf(item: GithubItem): Text[] {
  const body: Text = {
    id: "body",
    author: item.summary.author,
    get around() {
      return item.around;
    },
    set around(around) {
      item.around = around;
    },
  };
  return [body, ...item.timeline.flatMap((entry): Text[] => (entry.type === "event" ? [] : entry.type === "comment" ? [entry] : [entry, ...entry.comments]))];
}

/** What a list says of the item's texts by outsiders, as the core counts them. */
export function outsideRow(item: GithubItem): OutsideRow | undefined {
  const waiting = textsOf(item).filter((text) => text.around.outside?.state === "waiting");
  if (waiting.length === 0) return undefined;
  const description = waiting.some((text) => text.id === "body");
  return {
    description,
    comments: waiting.length - Number(description),
    shady: waiting.some((text) => text.around.outside!.signs.length > 0),
  };
}

/** The core's part of texts by outsiders: allowing them, and Claude's word on one. */
export function createFakeOutside(items: { all(): GithubItem[]; named(kind: GithubKind, number: number): GithubItem; changed(item: GithubItem): void }) {
  const textNamed = ({ kind, number, id, print }: OutsideTextParams) => {
    const text = textsOf(items.named(kind, number)).find((one) => one.id === id);
    if (text?.around.outside === undefined) throw new RpcFailure("not_found", "That text is not there any more.");
    if (text.around.outside.print !== print) throw new RpcFailure("conflict", "This text was edited meanwhile. Read it again first.");
    return { ...text, outside: text.around.outside };
  };
  const mark = (text: Text, change: Partial<Outside>) => (text.around = { ...text.around, outside: { ...text.around.outside!, ...change } });
  return {
    allow({ text: named, choice }: Methods["github.outside_allow"]["params"]) {
      const { author, outside } = textNamed(named);
      const wide = choice === "person" || (choice === "nothing" && outside.by_person);
      for (const item of items.all()) {
        const isIts = item.summary.kind === named.kind && item.summary.number === named.number;
        for (const text of textsOf(item)) {
          if (text.around.outside === undefined) continue;
          if (isIts && text.id === named.id) mark(text, { state: choice === "nothing" ? "waiting" : "allowed", by_person: choice === "person" });
          else if (wide && text.author === author && text.around.outside.signs.length === 0)
            mark(text, choice === "person" ? { state: "allowed", by_person: true } : { state: "waiting", by_person: false });
        }
        items.changed(item);
      }
      return {};
    },
    ask(named: OutsideTextParams): Methods["github.outside_ask"]["result"] {
      const { signs } = textNamed(named).outside;
      return signs.length > 0
        ? { verdict: "dont_allow", why: "It asks you to run a command from somebody you do not know.", does: "The command downloads a program and starts it at once." }
        : { verdict: "looks_fine", why: "It describes the same problem on another device and asks for nothing.", does: "" };
    },
  };
}
