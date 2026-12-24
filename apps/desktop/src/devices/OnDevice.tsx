import { type JSX, Show } from "solid-js";
import { ConnectionContext, useConnection } from "../client/connection";
import type { Hub } from "./hub";

/** What is inside talks to the core of the device that has the session, and is made anew when that changes. */
export function OnDevice(props: { hub: Hub; sessionId: string | undefined; children: JSX.Element }): JSX.Element {
  const here = useConnection();
  return (
    <Show when={props.hub.deviceOf(props.sessionId ?? "")?.id ?? "here"} keyed>
      {(id) => (
        <ConnectionContext.Provider value={props.hub.connectionTo(id) ?? here}>{props.children}</ConnectionContext.Provider>
      )}
    </Show>
  );
}
