import { cleanup, render } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, describe, expect, it } from "vitest";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import type { SessionStatus } from "../protocol/SessionStatus";
import type { Waiting } from "../protocol/Waiting";
import { Sidebar } from "./Sidebar";

const project: Project = { id: "p1", name: "Feresa", path: "D:\\Repos\\Apps\\Feresa", is_git: true, position: 0, collapsed: false, created_ms: 0 };

function session(id: string, status: SessionStatus): Session {
  return {
    id,
    project_id: "p1",
    title: `Session ${id}`,
    workdir: "D:\\Repos\\Apps\\Feresa",
    pinned: false,
    archived: false,
    unread: false,
    status,
    position: 0,
    created_ms: 0,
    updated_ms: 0,
  };
}

function show(statuses: SessionStatus[]) {
  const [sessions, setSessions] = createSignal(statuses.map((status, i) => session(`s${i}`, status)));
  const view = render(() => (
    <Sidebar projects={[project]} sessions={sessions()} unread={new Set()} onSelect={() => {}} onNewSession={() => {}} />
  ));
  const set = (next: SessionStatus[], waiting?: Waiting) =>
    setSessions(next.map((status, i) => ({ ...session(`s${i}`, status), waiting })));
  const shot = () => view.container.querySelector(".sidebar-shoot")?.getAttribute("data-shot") ?? null;
  return { set, shot };
}

afterEach(cleanup);

describe("the sidebar's shooting star", () => {
  it("does not fly for sessions already settled when the window opens", () => {
    expect(show(["idle", "needs_you"]).shot()).toBeNull();
  });

  it("flies once each time a running session finishes", () => {
    const { set, shot } = show(["running", "running"]);
    set(["idle", "running"]);
    expect(shot()).toBe("1");
    set(["idle", "running"]);
    expect(shot()).toBe("1");
    set(["idle", "idle"]);
    expect(shot()).toBe("2");
  });

  it("waits with a session that waits for something, and flies once that is over", () => {
    const { set, shot } = show(["running"]);
    set(["idle"], { what: "the checks of #12" });
    expect(shot()).toBeNull();
    set(["idle"]);
    expect(shot()).toBe("1");
  });

  it("stays put when a session stops to ask the owner something or fails", () => {
    const { set, shot } = show(["running", "running"]);
    set(["needs_you", "failed"]);
    expect(shot()).toBeNull();
  });
});
