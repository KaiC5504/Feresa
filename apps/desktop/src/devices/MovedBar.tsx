import { type JSX, Show } from "solid-js";
import type { DeviceKind } from "../protocol/DeviceKind";
import { useNow } from "../state/clock";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";
import { dayAndTime } from "./words";
import "../chat/Composer.css";
import "./moves.css";

/** In the message box's place while the session is on another device. */
export function MovedBar(props: {
  device: string;
  kind: DeviceKind;
  at?: number;
  /** Where the chat worked, on the line under the bar as under the box. */
  where?: JSX.Element;
  onUseHere(): void;
}) {
  const now = useNow();
  return (
    <div class="composer-dock">
      <div class="moved-bar ui-row">
        <Icon name={props.kind} />
        <p class="moved-words ui-grow">
          <b>Moved to {props.device}</b>
          <Show when={props.at}>{(at) => <span>{dayAndTime(at(), now())}</span>}</Show>
        </p>
        <Button onClick={props.onUseHere}>Use here again</Button>
      </div>
      <div class="composer-under">
        <div class="composer-where">{props.where}</div>
      </div>
    </div>
  );
}
