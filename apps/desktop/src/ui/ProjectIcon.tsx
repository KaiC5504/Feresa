import { type JSX, Show } from "solid-js";
import "./ProjectIcon.css";

/** A project's own icon; for one without, what stands in its place. */
export function ProjectIcon(props: { picture: string | undefined; children: JSX.Element }) {
  return (
    <Show when={props.picture} fallback={props.children}>
      {/* A picture the browser can drag would take over the drag that moves its project. */}
      {(picture) => <img class="project-icon" src={picture()} alt="" draggable={false} />}
    </Show>
  );
}
