import { cleanup, render } from "@solidjs/testing-library";
import { createRoot, createSignal, Show } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  createPanelMotion,
  FADE_OUT_MS,
  MotionEdge,
  nextPhase,
  type PanelPhase,
  ToggleSlot,
  WIDTH_MS,
} from "./panelMotion";
import { createPanelSize, RightPanel } from "./RightPanel";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

function motion(startShown: boolean, reduced = false) {
  const [shown, setShown] = createSignal(startShown);
  let dispose!: () => void;
  const panel = createRoot((d) => {
    dispose = d;
    return createPanelMotion(shown, () => reduced);
  });
  return { panel, setShown, dispose };
}

describe("panel motion", () => {
  it("starts_where_it_is_asked_to_without_moving", () => {
    expect(motion(true).panel.phase()).toBe("open");
    expect(motion(false).panel.phase()).toBe("closed");
  });

  it("closes_through_closing_mounted_until_the_fade_and_the_width_have_both_run", () => {
    const { panel, setShown } = motion(true);
    setShown(false);
    expect(panel.phase()).toBe("closing");
    expect(panel.mounted()).toBe(true);
    expect(panel.expanded()).toBe(false);
    vi.advanceTimersByTime(FADE_OUT_MS + WIDTH_MS - 1);
    expect(panel.phase()).toBe("closing");
    vi.advanceTimersByTime(1);
    expect(panel.phase()).toBe("closed");
    expect(panel.mounted()).toBe(false);
  });

  it("opens_through_opening_which_lasts_as_long_as_the_width_moves", () => {
    const { panel, setShown } = motion(false);
    setShown(true);
    expect(panel.phase()).toBe("opening");
    expect(panel.mounted()).toBe(true);
    // Shut until its edge has been laid out once.
    expect(panel.entering()).toBe(true);
    expect(panel.expanded()).toBe(false);
    panel.entered();
    expect(panel.expanded()).toBe(true);
    vi.advanceTimersByTime(WIDTH_MS);
    expect(panel.phase()).toBe("open");
  });

  it("turns_round_mid_close_without_ever_unmounting", () => {
    const { panel, setShown } = motion(true);
    const seen: PanelPhase[] = [];
    setShown(false);
    vi.advanceTimersByTime(300);
    setShown(true);
    seen.push(panel.phase());
    // The close's own timer must not land after the turn.
    for (let t = 0; t < FADE_OUT_MS + WIDTH_MS; t += 20) {
      vi.advanceTimersByTime(20);
      seen.push(panel.phase());
    }
    expect(seen[0]).toBe("opening");
    // Still mounted, so there is nothing to lay out shut first: it widens from where it is.
    expect(panel.entering()).toBe(false);
    expect(seen).not.toContain("closed");
    expect(seen.at(-1)).toBe("open");
  });

  it("turns_round_mid_open_and_closes_from_there_its_wait_started_over", () => {
    const { panel, setShown } = motion(false);
    setShown(true);
    vi.advanceTimersByTime(200);
    setShown(false);
    expect(panel.phase()).toBe("closing");
    vi.advanceTimersByTime(WIDTH_MS);
    expect(panel.phase()).toBe("closing");
    vi.advanceTimersByTime(FADE_OUT_MS);
    expect(panel.phase()).toBe("closed");
  });

  it("snaps_while_asked_to_and_moves_once_that_ends", () => {
    let snap = true;
    const [shown, setShown] = createSignal(false);
    const panel = createRoot(() => createPanelMotion(shown, () => snap));
    setShown(true);
    expect(panel.phase()).toBe("open");
    snap = false;
    setShown(false);
    expect(panel.phase()).toBe("closing");
  });

  it("a_snap_asked_for_mid_move_ends_the_move_where_it_was_going", () => {
    const [snap, setSnap] = createSignal(false);
    const [shown, setShown] = createSignal(true);
    const panel = createRoot(() => createPanelMotion(shown, snap));
    setShown(false);
    expect(panel.phase()).toBe("closing");
    setSnap(true);
    expect(panel.phase()).toBe("closed");
    expect(vi.getTimerCount()).toBe(0);

    setSnap(false);
    setShown(true);
    expect(panel.phase()).toBe("opening");
    setSnap(true);
    expect(panel.phase()).toBe("open");
    expect(panel.expanded()).toBe(true);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("snaps_both_ways_under_reduced_motion", () => {
    const { panel, setShown } = motion(true, true);
    setShown(false);
    expect(panel.phase()).toBe("closed");
    setShown(true);
    expect(panel.phase()).toBe("open");
    expect(vi.getTimerCount()).toBe(0);
  });

  it("stops_its_timer_when_disposed", () => {
    const { setShown, dispose } = motion(true);
    setShown(false);
    dispose();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("nextPhase_covers_every_phase_both_ways", () => {
    const phases: PanelPhase[] = ["open", "opening", "closing", "closed"];
    expect(phases.map((p) => nextPhase(p, true, false))).toEqual(["open", "opening", "opening", "opening"]);
    expect(phases.map((p) => nextPhase(p, false, false))).toEqual(["closing", "closing", "closing", "closed"]);
    expect(phases.map((p) => nextPhase(p, true, true))).toEqual(["open", "open", "open", "open"]);
    expect(phases.map((p) => nextPhase(p, false, true))).toEqual(["closed", "closed", "closed", "closed"]);
  });
});

describe("motion edge", () => {
  function Edge(props: { shown: () => boolean; toggle?: HTMLElement; snap?: boolean }) {
    const panel = createPanelMotion(props.shown, () => props.snap ?? false);
    return (
      <Show when={panel.mounted()}>
        <MotionEdge motion={panel} class="edge" width="300px" shut="0px" toggle={() => props.toggle}>
          <button type="button">inside</button>
        </MotionEdge>
      </Show>
    );
  }

  it("mounts_shut_then_eases_to_its_width_and_goes_shut_before_it_unmounts", () => {
    const laidOutAt: string[] = [];
    const measure = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (
      this: HTMLElement,
    ) {
      laidOutAt.push(this.style.width);
      return new DOMRect();
    });
    const [shown, setShown] = createSignal(false);
    const view = render(() => <Edge shown={shown} />);
    setShown(true);
    measure.mockRestore();
    const edge = view.container.querySelector<HTMLElement>(".edge")!;
    // Laid out shut on mount, then flipped to its width in the same task, so the width transitions.
    expect(laidOutAt).toEqual(["0px"]);
    expect(edge.style.width).toBe("300px");
    expect(edge.getAttribute("data-motion")).toBe("opening");
    expect(edge.hasAttribute("data-expanded")).toBe(true);
    expect(edge.style.getPropertyValue("--edge-w")).toBe("300px");

    setShown(false);
    expect(edge.style.width).toBe("0px");
    expect(edge.hasAttribute("data-expanded")).toBe(false);
    expect(view.container.querySelector(".edge")).toBe(edge);
    vi.advanceTimersByTime(FADE_OUT_MS + WIDTH_MS);
    expect(view.container.querySelector(".edge")).toBeNull();
  });

  it("keeps_the_right_panels_edge_through_a_session_switch_mid_opening_its_cards_made_afresh", () => {
    const [shown, setShown] = createSignal(false);
    const [session, setSession] = createSignal("a");
    const view = render(() => {
      const panel = createPanelMotion(shown, () => false);
      return (
        <Show when={panel.mounted()}>
          <RightPanel size={createPanelSize()} motion={panel} session={session()}>
            {(id) => <p>cards of {id}</p>}
          </RightPanel>
        </Show>
      );
    });
    setShown(true);
    vi.advanceTimersByTime(100);
    const edge = view.container.querySelector<HTMLElement>(".right-panel-edge")!;
    const before = view.getByText("cards of a").closest(".right-panel");

    setSession("b");
    expect(view.container.querySelector(".right-panel-edge")).toBe(edge);
    expect(edge.getAttribute("data-motion")).toBe("opening");
    expect(view.getByText("cards of b").closest(".right-panel")).not.toBe(before);
    expect(view.queryByText("cards of a")).toBeNull();
  });

  it("hands_the_keyboard_to_its_toggle_when_it_snaps_shut_under_reduced_motion", () => {
    const [shown, setShown] = createSignal(true);
    let toggle!: HTMLButtonElement;
    const view = render(() => (
      <>
        <button type="button" ref={toggle}>
          row toggle
        </button>
        <Edge shown={shown} snap toggle={toggle} />
      </>
    ));
    view.getByRole("button", { name: "inside" }).focus();
    setShown(false);
    expect(view.container.querySelector(".edge")).toBeNull();
    expect(document.activeElement).toBe(toggle);
  });

  it("takes_no_keyboard_or_pointer_while_it_closes_and_does_again_when_turned_round", () => {
    const [shown, setShown] = createSignal(true);
    const view = render(() => <Edge shown={shown} />);
    const edge = view.container.querySelector<HTMLElement>(".edge")!;
    expect(edge.hasAttribute("inert")).toBe(false);
    setShown(false);
    expect(edge.hasAttribute("inert")).toBe(true);
    vi.advanceTimersByTime(200);
    setShown(true);
    expect(edge.hasAttribute("inert")).toBe(false);
  });

  it("starts_open_at_its_width_with_nothing_to_ease", () => {
    const view = render(() => <Edge shown={() => true} />);
    const edge = view.container.querySelector<HTMLElement>(".edge")!;
    expect(edge.style.width).toBe("300px");
    expect(edge.getAttribute("data-motion")).toBe("open");
    // The stylesheet's durations are the timers'.
    expect(edge.style.getPropertyValue("--fade-ms")).toBe(`${FADE_OUT_MS}ms`);
    expect(edge.style.getPropertyValue("--width-ms")).toBe(`${WIDTH_MS}ms`);
  });

  it("hands_the_keyboard_to_the_toggle_when_it_closes_with_focus_inside", () => {
    const toggle = document.createElement("button");
    document.body.append(toggle);
    const [shown, setShown] = createSignal(true);
    const view = render(() => <Edge shown={shown} toggle={toggle} />);
    view.getByRole("button", { name: "inside" }).focus();
    setShown(false);
    expect(document.activeElement).toBe(toggle);
    expect(view.container.querySelector(".edge")!.hasAttribute("inert")).toBe(true);
    toggle.remove();
  });

  it("leaves_focus_alone_when_it_was_elsewhere", () => {
    const toggle = document.createElement("button");
    const other = document.createElement("input");
    document.body.append(toggle, other);
    const [shown, setShown] = createSignal(true);
    render(() => <Edge shown={shown} toggle={toggle} />);
    other.focus();
    setShown(false);
    expect(document.activeElement).toBe(other);
    toggle.remove();
    other.remove();
  });
});

describe("toggle slot", () => {
  function slotFor(snap: boolean) {
    const [shown, setShown] = createSignal(true);
    const view = render(() => {
      const panel = createPanelMotion(shown, () => snap);
      return (
        <ToggleSlot side="start" open={!shown()} moving={panel.moving()}>
          <button type="button">Sidebar</button>
        </ToggleSlot>
      );
    });
    const slot = view.container.querySelector<HTMLElement>(".toggle-slot")!;
    const state = () => ({
      open: slot.hasAttribute("data-open"),
      moving: slot.hasAttribute("data-moving"),
      inert: slot.inert,
      hidden: slot.getAttribute("aria-hidden"),
    });
    return { setShown, state };
  }

  it("opens_as_its_panel_closes_and_eases_only_while_the_panel_moves", () => {
    const { setShown, state } = slotFor(false);
    expect(state()).toEqual({ open: false, moving: false, inert: true, hidden: "true" });

    setShown(false);
    expect(state()).toEqual({ open: true, moving: true, inert: false, hidden: null });
    vi.advanceTimersByTime(FADE_OUT_MS + WIDTH_MS);
    expect(state()).toEqual({ open: true, moving: false, inert: false, hidden: null });

    setShown(true);
    expect(state()).toEqual({ open: false, moving: true, inert: true, hidden: "true" });
    vi.advanceTimersByTime(WIDTH_MS);
    expect(state().moving).toBe(false);
  });

  it("is_simply_there_or_not_when_its_panel_snaps", () => {
    const { setShown, state } = slotFor(true);
    setShown(false);
    expect(state()).toEqual({ open: true, moving: false, inert: false, hidden: null });
    setShown(true);
    expect(state()).toEqual({ open: false, moving: false, inert: true, hidden: "true" });
  });
});
