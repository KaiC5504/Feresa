import type { Accessor } from "solid-js";
import type { Item } from "../../protocol/Item";
import type { ItemBody } from "../../protocol/ItemBody";
import type { StepStatus } from "../../protocol/StepStatus";
import { heldReason } from "../runs";
import type { ThreadStore } from "../threadStore";

export type ItemProps = { item: Accessor<Item>; store: ThreadStore };

export type BodyOf<T extends ItemBody["type"]> = Extract<ItemBody, { type: T }>;

/** The item's body as the kind its view was chosen for. */
export function bodyOf<T extends ItemBody["type"]>(item: Accessor<Item>, _type: T): Accessor<BodyOf<T>> {
  return () => item().body as BodyOf<T>;
}

/** Whether the item has a row. `other` items hold lines the agent sent that are not for the chat. */
export function hasRow(item: Item): boolean {
  return item.body.type !== "other";
}

export const NOT_SENT = "That did not send. Try again.";
/** What was asked in a session that has left this device, and nobody can answer here. */
export const NOT_ANSWERED = "Not answered";

/** Whether the item's fold is open, kept in the store. */
export function foldState(props: ItemProps) {
  return props.store.local(props.item().id, "open", false);
}

/** A step's status as its row tells it: a call Feresa kept from running has not failed. */
export function shownStatus(body: BodyOf<"tool_step" | "subagent">): StepStatus | "held" {
  return heldReason(body) === undefined ? body.status : "held";
}

export const stepStatusText: Record<StepStatus | "held", string> = {
  pending: "Waiting",
  running: "Running",
  done: "Done",
  failed: "Failed",
  denied: "Denied",
  stopped: "Stopped",
  held: "Held",
};
