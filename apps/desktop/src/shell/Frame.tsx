import { type JSX, Show } from "solid-js";
import "./Frame.css";
import { MotionEdge, type PanelMotion } from "./panelMotion";
import { createResizable } from "./resize";

export function Frame(props: {
  sidebar: JSX.Element;
  children: JSX.Element;
  /** The sidebar's own showing and hiding, which its button in the tab row follows too. */
  motion: PanelMotion;
  /** Takes the keyboard when the sidebar closes with focus inside it. */
  sidebarToggle?: () => HTMLElement | undefined;
}) {
  const sidebar = createResizable({ key: "feresa.sidebar.w", min: 200, max: 480, initial: 280, edge: "right" });

  return (
    <div
      class="frame"
      data-sidebar={props.motion.mounted() ? "shown" : "hidden"}
      style={{ "--sidebar-w": `${sidebar.width()}px` }}
    >
      <Show when={props.motion.mounted()}>
        <MotionEdge
          motion={props.motion}
          class="frame-sidebar"
          width="var(--sidebar-w)"
          shut="var(--inset)"
          toggle={props.sidebarToggle}
        >
          {props.sidebar}
          <sidebar.Handle label="Resize sidebar" class="sidebar-resize" />
        </MotionEdge>
      </Show>
      <div class="frame-content ui-grow">{props.children}</div>
    </div>
  );
}
