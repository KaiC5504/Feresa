import type { JSX } from "solid-js";
import "./Island.css";

export function Island(props: { children: JSX.Element }) {
  return <div class="island ui-stack ui-grow">{props.children}</div>;
}
