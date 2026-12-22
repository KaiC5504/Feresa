import { render } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { describe, expect, it } from "vitest";
import type { SessionStatus } from "../protocol/SessionStatus";
import { StatusMark } from "./StatusMark";

describe("status mark", () => {
  it("draws every state in its own shape", () => {
    const drawn = (["running", "needs_you", "failed", "idle"] as const).map((status) => {
      const { container, unmount } = render(() => <StatusMark status={status} />);
      const shape = container.querySelector("svg g")!.innerHTML;
      unmount();
      return shape;
    });
    const { container } = render(() => <StatusMark status="idle" unread />);
    drawn.push(container.querySelector("svg g")!.innerHTML);
    expect(new Set(drawn).size).toBe(5);
  });

  it("twinkles only while running", () => {
    const [status, setStatus] = createSignal<SessionStatus>("running");
    const { container } = render(() => <StatusMark status={status()} />);
    expect(container.querySelectorAll(".status-mark-star")).toHaveLength(2);
    for (const next of ["needs_you", "failed", "idle"] as const) {
      setStatus(next);
      expect(container.querySelectorAll(".status-mark-star")).toHaveLength(0);
    }
  });

  it("eases in when the state changes, not when it first shows", () => {
    const [status, setStatus] = createSignal<SessionStatus>("running");
    const { container } = render(() => <StatusMark status={status()} />);
    const svg = container.querySelector("svg");
    expect(container.querySelector(".status-mark-changed")).toBeNull();
    setStatus("needs_you");
    expect(container.querySelector(".status-mark-changed")).not.toBeNull();
    expect(container.querySelector("svg")).toBe(svg);
  });

  it("says unread with the status, and an unread idle chat as finished", () => {
    const [unread, setUnread] = createSignal(true);
    const [status, setStatus] = createSignal<SessionStatus>("running");
    const { getByRole } = render(() => <StatusMark status={status()} unread={unread()} />);
    const label = () => getByRole("img").getAttribute("aria-label");
    expect(label()).toBe("Running, unread");
    setStatus("idle");
    expect(label()).toBe("Finished, unread");
    setUnread(false);
    expect(label()).toBe("Idle");
  });
});
