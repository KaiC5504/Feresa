import type { JSX } from "solid-js";
import "./Island.css";

export function Island(props: { children: JSX.Element }) {
  return <div class="island">{props.children}</div>;
}
