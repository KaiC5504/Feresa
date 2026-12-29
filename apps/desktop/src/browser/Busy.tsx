import type { JSX } from "solid-js";
import { StatusMark } from "../ui/StatusMark";
import "./Busy.css";

/** Stands in a tab for what is on its way there. */
export const Busy = (props: { children: JSX.Element }) => (
  <div class="busy in-stack" role="status">
    <StatusMark status="running" />
    <span>{props.children}</span>
  </div>
);
