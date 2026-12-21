import type { JSX } from "solid-js";
import "./Card.css";

export function Card(props: { children: JSX.Element; flush?: boolean }) {
  return (
    <div class="card" classList={{ "card-flush": props.flush === true }}>
      {props.children}
    </div>
  );
}
