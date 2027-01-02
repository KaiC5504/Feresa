import { render } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { describe, expect, it } from "vitest";
import { type MarkStatus, StatusMark } from "./StatusMark";

describe("status mark", () => {
  it("draws every state in its own shape", () => {
    const drawn = (["running", "waiting", "needs_you", "failed", "idle"] as const).map((status) => {
      const { container, unmount } = render(() => <StatusMark status={status} />);
      const shape = container.querySelector(".status-mark-shape")!.innerHTML;
      unmount();
      return shape;
    });
    const { container } = render(() => <StatusMark status="idle" unread />);
    drawn.push(container.querySelector(".status-mark-shape")!.innerHTML);
    expect(new Set(drawn).size).toBe(6);
  });

  it("twinkles only while running", () => {
    const [status, setStatus] = createSignal<MarkStatus>("running");
    const { container } = render(() => <StatusMark status={status()} />);
    expect(container.querySelectorAll(".twinkle")).toHaveLength(2);
    for (const next of ["waiting", "needs_you", "failed", "idle"] as const) {
      setStatus(next);
      expect(container.querySelectorAll(".twinkle")).toHaveLength(0);
    }
  });

  it("eases in when the state changes, not when it first shows", () => {
    const [status, setStatus] = createSignal<MarkStatus>("running");
    const { container } = render(() => <StatusMark status={status()} />);
    const mark = container.querySelector(".status-mark");
    expect(container.querySelector(".status-mark-changed")).toBeNull();
    setStatus("needs_you");
    expect(container.querySelector(".status-mark-changed")).not.toBeNull();
    expect(container.querySelector(".status-mark")).toBe(mark);
  });

  it("says unread with the status, and an unread idle chat as finished", () => {
    const [unread, setUnread] = createSignal(true);
    const [status, setStatus] = createSignal<MarkStatus>("running");
    const { getByRole } = render(() => <StatusMark status={status()} unread={unread()} />);
    const label = () => getByRole("img").getAttribute("aria-label");
    expect(label()).toBe("Running, unread");
    setStatus("waiting");
    expect(label()).toBe("Waiting, unread");
    setStatus("idle");
    expect(label()).toBe("Finished, unread");
    setUnread(false);
    expect(label()).toBe("Idle");
  });
});
