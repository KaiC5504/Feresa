import type { JSX } from "solid-js";
import type { DeviceKind } from "../protocol/DeviceKind";
import { Icon } from "../ui/Icon";
import "../chat/Composer.css";
import "./moves.css";

/** In the message box's place while the device the session runs on cannot be reached. */
export function OffBar(props: { why: string; kind: DeviceKind; where?: JSX.Element }) {
  return (
    <div class="composer-dock">
      <div class="moved-bar ui-row" role="status">
        <Icon name={props.kind} />
        <p class="moved-words ui-grow">
          <b>{props.why}</b>
          <span>You can go on here once it is back.</span>
        </p>
      </div>
      <div class="composer-under">
        <div class="composer-where">{props.where}</div>
      </div>
    </div>
  );
}
