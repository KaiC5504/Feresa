import "./devices.css";

/** Whether a device is on, in a point and a word, with `more` after it. */
export function DevicePoint(props: { on: boolean; more?: string }) {
  return (
    <>
      <i class="device-point" data-on={props.on ? "" : undefined} />
      <span>
        {props.on ? "On" : "Off"}
        {props.more}
      </span>
    </>
  );
}
