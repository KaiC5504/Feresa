import "./devices.css";

/** Whether a device is on, in a point and a word, or `word` in its place, with `more` after it. */
export function DevicePoint(props: { on: boolean; word?: string; more?: string }) {
  return (
    <>
      <i class="device-point" data-on={props.on ? "" : undefined} />
      <span>
        {props.word ?? (props.on ? "On" : "Off")}
        {props.more}
      </span>
    </>
  );
}
