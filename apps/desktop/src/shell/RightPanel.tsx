import { children, type JSX, Show } from "solid-js";
import { MotionEdge, type PanelMotion } from "./panelMotion";
import { createResizable, type Resizable } from "./resize";
import "./RightPanel.css";

/** The panel's width, kept across sessions and starts; the panel itself comes and goes with them. */
export const createPanelSize = () =>
  createResizable({ key: "feresa.panel.w", min: 280, max: 560, initial: 360, edge: "left" });

/**
 * The cards are made afresh for each session; the edge around them stays, so a session switch
 * while the panel moves does not restart or jump its width.
 */
export function RightPanel(props: {
  size: Resizable;
  motion: PanelMotion;
  session: string | undefined;
  /** Over the cards at the right, outside their scrolling, so it is always in reach. */
  head?: JSX.Element;
  toggle?: () => HTMLElement | undefined;
  /** Under the cards, outside their scrolling. */
  foot?: JSX.Element;
  children: (sessionId: string) => JSX.Element;
}) {
  const head = children(() => props.head);
  return (
    <MotionEdge
      motion={props.motion}
      class="right-panel-edge"
      width={`${props.size.width()}px`}
      shut="0px"
      toggle={props.toggle}
    >
      <props.size.Handle label="Resize right panel" class="panel-resize" />
      <aside class="right-panel-column ui-stack" aria-label="Session details">
        <Show when={head()}>
          <div class="right-panel-head motion-piece">{head()}</div>
        </Show>
        <Show when={props.session} keyed>
          {(sessionId) => <div class="right-panel motion-pieces ui-stack">{props.children(sessionId)}</div>}
        </Show>
        {props.foot}
      </aside>
    </MotionEdge>
  );
}
