import "./Skeleton.css";

export function Skeleton(props: { width?: string; height?: string; radius?: string }) {
  return (
    <div
      class="skeleton"
      aria-hidden="true"
      style={{ width: props.width, height: props.height, "border-radius": props.radius }}
    />
  );
}
