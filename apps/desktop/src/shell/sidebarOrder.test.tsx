import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import { reorder } from "../state/order";
import { Sidebar } from "./Sidebar";
import { LONG_PRESS_MS } from "./sortable";

const ROW = 38;
const PITCH = 40;

function project(id: string, name: string, extra: Partial<Project> = {}): Project {
  return { id, name, path: `D:\\Repos\\Apps\\${name}`, is_git: true, position: 0, collapsed: false, created_ms: 0, ...extra };
}

function session(id: string, projectId: string, position: number, extra: Partial<Session> = {}): Session {
  return {
    id,
    project_id: projectId,
    title: `Session ${id}`,
    workdir: `D:\\Repos\\Apps\\${projectId}`,
    pinned: false,
    archived: false,
    unread: false,
    status: "idle",
    position,
    created_ms: 0,
    updated_ms: Date.now(),
    ...extra,
  };
}

/**
 * jsdom lays nothing out, so each sortable item is placed by its index among its siblings, one
 * pitch apart, and moved by its own transform; the list itself spans a tall window.
 */
function layOut() {
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    const el = this as HTMLElement;
    if (el.classList.contains("sidebar-list")) return DOMRect.fromRect({ x: 0, y: -1000, width: 280, height: 6000 });
    if (el.dataset.sortId === undefined) return DOMRect.fromRect({ x: 0, y: 0, width: 0, height: 0 });
    const siblings = [...el.parentElement!.children].filter((s) => (s as HTMLElement).dataset.sortId !== undefined);
    const moved = Number(/translate3d\([^,]+, (-?[\d.]+)px/.exec(el.style.transform)?.[1] ?? 0);
    return DOMRect.fromRect({ x: 0, y: siblings.indexOf(el) * PITCH + moved, width: 260, height: ROW });
  });
}

function renderSidebar(
  seed: { projects?: Project[]; sessions?: Session[]; selected?: string; unread?: string[]; fixedSessions?: boolean } = {},
) {
  const [projects, setProjects] = createSignal(seed.projects ?? [project("p1", "Feresa"), project("p2", "Lockbox", { position: 1 })]);
  const [sessions, setSessions] = createSignal(
    seed.sessions ?? [session("s1", "p1", 0), session("s2", "p1", 1), session("s3", "p1", 2), session("s4", "p2", 3)],
  );
  const calls = {
    select: vi.fn(),
    remove: vi.fn(),
    sessions: vi.fn((ids: string[]) => setSessions((all) => reorder(all, ids))),
    projects: vi.fn((ids: string[]) => setProjects((all) => reorder(all, ids))),
    collapse: vi.fn((id: string, collapsed: boolean) =>
      setProjects((all) => all.map((p) => (p.id === id ? { ...p, collapsed } : p))),
    ),
  };
  const view = render(() => (
    <Sidebar
      projects={projects()}
      sessions={sessions()}
      selected={seed.selected}
      unread={new Set(seed.unread)}
      onSelect={calls.select}
      onRemoveSession={calls.remove}
      onNewSession={() => {}}
      onReorderSessions={seed.fixedSessions ? undefined : calls.sessions}
      onReorderProjects={calls.projects}
      onCollapse={calls.collapse}
    />
  ));
  const row = (id: string) => view.getByRole("option", { name: new RegExp(`Session ${id}\\b`) });
  const titles = (listName: string) =>
    within(view.getByRole("listbox", { name: new RegExp(`^${listName}`) }))
      .getAllByRole("option")
      .map((o) => o.querySelector(".sidebar-row-title")!.textContent);
  const folder = (name: string) => view.getByRole("button", { name: new RegExp(`^${name}`) });
  const announced = () => view.container.querySelector(".sidebar-announce")!.textContent;
  return { view, calls, row, titles, folder, announced, setSessions };
}

/** A transform as the page reads it back. */
const shift = (px: number) => `translate3d(0px, ${px}px, 0px)`;

const at = (y: number) => ({ pointerId: 1, button: 0, clientX: 40, clientY: y, bubbles: true });

function press(el: Element, y: number) {
  fireEvent.pointerDown(el, at(y));
}

function moveTo(y: number) {
  fireEvent.pointerMove(window, at(y));
}

function release(el: Element, y: number) {
  fireEvent.pointerUp(window, at(y));
  // The browser clicks whatever was pressed and released.
  fireEvent.click(el);
}

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  layOut();
});

afterEach(() => {
  cleanup();
  // A drag's release swallows the click that follows it for a while.
  vi.runOnlyPendingTimers();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("a session that is safe to remove", () => {
  it("shows a bin in place of its time, which asks to delete it without selecting it", () => {
    const { view, row, calls, setSessions } = renderSidebar({
      sessions: [session("s1", "p1", 0, { safe_to_remove: true }), session("s2", "p1", 1)],
    });
    expect(row("s1").querySelector("time")).toBeNull();
    expect(row("s2").querySelector("time")).not.toBeNull();
    const bin = view.getByRole("img", { name: "Safe to remove" });
    expect(bin.getAttribute("title")).toBe("Safe to remove");
    press(bin, 20);
    vi.advanceTimersByTime(LONG_PRESS_MS + 1);
    expect(row("s1").hasAttribute("data-held")).toBe(false);
    fireEvent.click(bin);
    expect(calls.remove.mock.calls).toEqual([["s1"]]);
    expect(calls.select).not.toHaveBeenCalled();

    setSessions((all) => all.map((s) => ({ ...s, safe_to_remove: undefined })));
    expect(row("s1").querySelector("time")).not.toBeNull();
    expect(view.queryByRole("img", { name: "Safe to remove" })).toBeNull();
  });
});

describe("dragging a session", () => {
  it("lifts after a long press held still, follows the pointer and reorders on release", () => {
    const { row, calls, titles, announced } = renderSidebar();
    const held = row("s1");
    press(held, 20);
    vi.advanceTimersByTime(LONG_PRESS_MS - 1);
    expect(held.hasAttribute("data-held")).toBe(false);
    vi.advanceTimersByTime(1);
    expect(held.hasAttribute("data-held")).toBe(true);

    // Past the middle of the next row: the held row follows, the next steps up into its place.
    moveTo(20 + 45);
    expect(held.style.transform).toBe(shift(45));
    expect(row("s2").style.transform).toBe(shift(-PITCH));
    expect(row("s3").style.transform).toBe("");

    release(held, 65);
    expect(calls.sessions).toHaveBeenCalledExactlyOnceWith(["s2", "s1", "s3"]);
    expect(calls.select).not.toHaveBeenCalled();
    expect(titles("Feresa")).toEqual(["Session s2", "Session s1", "Session s3"]);
    expect(held.hasAttribute("data-held")).toBe(false);
    expect(row("s1").style.transform).toBe("");
    expect(announced()).toBe("Session s1: 2 of 3.");

    // The same element is kept and moved, so the next click opens it again.
    vi.advanceTimersByTime(1);
    fireEvent.click(row("s1"));
    expect(calls.select).toHaveBeenCalledExactlyOnceWith("s1");
  });

  it("stays a click when released before the long press", () => {
    const { row, calls } = renderSidebar();
    press(row("s2"), 60);
    vi.advanceTimersByTime(LONG_PRESS_MS - 80);
    release(row("s2"), 60);
    vi.advanceTimersByTime(LONG_PRESS_MS);
    expect(row("s2").hasAttribute("data-held")).toBe(false);
    expect(calls.select).toHaveBeenCalledExactlyOnceWith("s2");
    expect(calls.sessions).not.toHaveBeenCalled();
  });

  it("does not lift once the pointer moves more than a few pixels, or the list scrolls, before the long press", () => {
    const { view, row, calls } = renderSidebar();
    press(row("s1"), 20);
    moveTo(20 + 3);
    moveTo(20 + 6);
    vi.advanceTimersByTime(LONG_PRESS_MS * 2);
    expect(row("s1").hasAttribute("data-held")).toBe(false);
    moveTo(120);
    fireEvent.pointerUp(window, at(120));

    press(row("s1"), 20);
    fireEvent.scroll(view.container.querySelector(".sidebar-list")!);
    vi.advanceTimersByTime(LONG_PRESS_MS * 2);
    expect(row("s1").hasAttribute("data-held")).toBe(false);
    fireEvent.pointerUp(window, at(20));
    expect(calls.sessions).not.toHaveBeenCalled();
  });

  it("puts the row back on Esc, and the release after it is not a click", () => {
    const { row, calls, titles, announced } = renderSidebar();
    const held = row("s1");
    press(held, 20);
    vi.advanceTimersByTime(LONG_PRESS_MS);
    moveTo(20 + 90);
    expect(row("s3").style.transform).toBe(shift(-PITCH));

    const esc = fireEvent.keyDown(held, { key: "Escape" });
    expect(esc).toBe(false);
    expect(held.hasAttribute("data-held")).toBe(false);
    for (const id of ["s1", "s2", "s3"]) expect(row(id).style.transform).toBe("");
    expect(announced()).toBe("Session s1 put back.");

    moveTo(20 + 200);
    expect(held.style.transform).toBe("");
    release(held, 220);
    expect(calls.sessions).not.toHaveBeenCalled();
    expect(calls.select).not.toHaveBeenCalled();
    expect(titles("Feresa")).toEqual(["Session s1", "Session s2", "Session s3"]);
  });

  it("the press that lifted a row is not a click, even when the click comes late", () => {
    const { row, calls } = renderSidebar();
    const lift = (id: string) => {
      press(row(id), 20);
      vi.advanceTimersByTime(LONG_PRESS_MS);
      fireEvent.pointerUp(window, at(20));
    };
    // A touch tap's click can come a while after the release.
    lift("s1");
    vi.advanceTimersByTime(150);
    fireEvent.click(row("s1"));
    expect(calls.select).not.toHaveBeenCalled();
    fireEvent.click(row("s1"));
    expect(calls.select).toHaveBeenCalledExactlyOnceWith("s1");

    // A new press, or enough time, means the next click is the owner's.
    lift("s1");
    fireEvent.pointerDown(row("s2"), { ...at(60), pointerId: 2 });
    fireEvent.pointerUp(window, { ...at(60), pointerId: 2 });
    fireEvent.click(row("s2"));
    expect(calls.select).toHaveBeenLastCalledWith("s2");
    lift("s1");
    vi.advanceTimersByTime(400);
    fireEvent.click(row("s3"));
    expect(calls.select).toHaveBeenLastCalledWith("s3");
  });

  it("keeps a held row under the pointer when the wheel scrolls the list", () => {
    const { view, row } = renderSidebar();
    const list = view.container.querySelector<HTMLElement>(".sidebar-list")!;
    let scrolled = 0;
    Object.defineProperty(list, "scrollTop", { configurable: true, get: () => scrolled, set: (v: number) => (scrolled = v) });
    const held = row("s1");
    press(held, 20);
    vi.advanceTimersByTime(LONG_PRESS_MS);
    moveTo(20 + 10);
    expect(held.style.transform).toBe(shift(10));

    scrolled = 35;
    fireEvent.scroll(list);
    expect(held.style.transform).toBe(shift(45));
    expect(row("s2").style.transform).toBe(shift(-PITCH));
    fireEvent.pointerUp(window, at(30));
  });

  it("stays within its own project however far it is dragged", () => {
    const { row, calls } = renderSidebar();
    const held = row("s2");
    press(held, 60);
    vi.advanceTimersByTime(LONG_PRESS_MS);
    moveTo(60 + 2000);
    expect(held.style.transform).toBe(shift(PITCH));
    release(held, 2060);
    expect(calls.sessions).toHaveBeenCalledExactlyOnceWith(["s1", "s3", "s2"]);
  });

  it("reorders the pinned among themselves", () => {
    const { row, calls, titles } = renderSidebar({
      sessions: [
        session("s1", "p1", 0, { pinned: true }),
        session("s2", "p1", 1),
        session("s4", "p2", 2, { pinned: true }),
      ],
    });
    press(row("s4"), 60);
    vi.advanceTimersByTime(LONG_PRESS_MS);
    moveTo(60 - 30);
    release(row("s4"), 30);
    expect(calls.sessions).toHaveBeenCalledExactlyOnceWith(["s4", "s1"]);
    expect(titles("Pinned")).toEqual(["Session s4", "Session s1"]);
  });
});

describe("sessions grouped by status", () => {
  const mixed = () => [
    session("s1", "p1", 0),
    session("s2", "p1", 1),
    session("s3", "p1", 2, { status: "running" }),
    session("s4", "p1", 3, { status: "needs_you" }),
    session("s5", "p1", 4),
  ];
  const patch = (id: string, extra: Partial<Session>) => (all: Session[]) =>
    all.map((s) => (s.id === id ? { ...s, ...extra } : s));

  it("shows the active, then the done, then the idle", () => {
    const { titles } = renderSidebar({ sessions: mixed(), unread: ["s5"] });
    expect(titles("Feresa")).toEqual(["Session s3", "Session s4", "Session s5", "Session s1", "Session s2"]);
  });

  it("holds a dragged row to its own group", () => {
    const { row, calls, titles } = renderSidebar({ sessions: mixed() });
    const held = row("s4");
    press(held, 60);
    vi.advanceTimersByTime(LONG_PRESS_MS);
    moveTo(2000);
    expect(held.style.transform).toBe(shift(0));
    moveTo(-2000);
    expect(held.style.transform).toBe(shift(-PITCH));
    release(held, -2000);
    expect(calls.sessions).toHaveBeenCalledExactlyOnceWith(["s4", "s3"]);
    expect(titles("Feresa").slice(0, 2)).toEqual(["Session s4", "Session s3"]);
  });

  it("holds Alt+Up and Alt+Down to the group too", () => {
    const { row, calls, announced } = renderSidebar({ sessions: mixed() });
    fireEvent.keyDown(row("s1"), { key: "ArrowUp", altKey: true });
    expect(calls.sessions).not.toHaveBeenCalled();
    expect(announced()).toBe("Session s1 is already first.");
    fireEvent.keyDown(row("s1"), { key: "ArrowDown", altKey: true });
    expect(calls.sessions).toHaveBeenCalledExactlyOnceWith(["s2", "s1", "s5"]);
  });

  it("keeps the keyboard on a row that moves to another group", () => {
    const { row, titles, setSessions } = renderSidebar({ sessions: mixed() });
    row("s5").focus();
    setSessions(patch("s5", { status: "running", position: -1 }));
    expect(titles("Feresa")[0]).toBe("Session s5");
    expect(document.activeElement).toBe(row("s5"));
  });

  it("slides the rows a new status moved, and none when the order stays", () => {
    const animate = vi.fn(() => ({ finished: new Promise(() => {}) }) as unknown as Animation);
    Object.assign(Element.prototype, { animate });
    try {
      const { setSessions } = renderSidebar({ sessions: mixed() });
      setSessions(patch("s1", { title: "Session s1 again" }));
      expect(animate).not.toHaveBeenCalled();
      setSessions(patch("s1", { status: "running", position: -1 }));
      expect(animate).toHaveBeenCalledTimes(3);
      expect(animate).toHaveBeenCalledWith(
        [{ transform: `translate3d(0, ${2 * PITCH}px, 0)` }, { transform: "none" }],
        expect.anything(),
      );
    } finally {
      delete (Element.prototype as Partial<Element>).animate;
    }
  });

  it("keeps the order while a row is held, and sorts when it lands", () => {
    const { row, titles, setSessions } = renderSidebar({ sessions: mixed() });
    const before = titles("Feresa");
    press(row("s1"), 100);
    vi.advanceTimersByTime(LONG_PRESS_MS);
    setSessions(patch("s5", { status: "running", position: -1 }));
    expect(titles("Feresa")).toEqual(before);
    moveTo(100 + PITCH);
    release(row("s1"), 100 + PITCH);
    expect(titles("Feresa")).toEqual(["Session s5", "Session s3", "Session s4", "Session s2", "Session s1"]);
  });

  it("leaves a session that joined another group during the drag first in it", () => {
    const { row, calls, titles, setSessions } = renderSidebar({
      sessions: [session("r1", "p1", -3, { status: "running" }), session("a", "p1", 0), session("b", "p1", 1), session("c", "p1", 2)],
    });
    press(row("a"), 60);
    vi.advanceTimersByTime(LONG_PRESS_MS);
    setSessions(patch("c", { status: "running", position: -4 }));
    moveTo(60 + PITCH);
    release(row("a"), 60 + PITCH);
    expect(calls.sessions).toHaveBeenCalledExactlyOnceWith(["b", "a"]);
    expect(titles("Feresa")).toEqual(["Session c", "Session r1", "Session b", "Session a"]);
  });

  it("puts a held row that joined another group first in it, wherever it is dropped", () => {
    const { row, calls, titles, announced, setSessions } = renderSidebar({
      sessions: [
        session("x", "p1", -3, { status: "running" }),
        session("y", "p1", -2, { status: "running" }),
        session("d", "p1", -1, { status: "failed" }),
      ],
    });
    press(row("x"), 20);
    vi.advanceTimersByTime(LONG_PRESS_MS);
    setSessions(patch("x", { status: "idle", position: -4 }));
    moveTo(20 + PITCH);
    release(row("x"), 20 + PITCH);
    expect(calls.sessions).not.toHaveBeenCalled();
    expect(titles("Feresa")).toEqual(["Session y", "Session x", "Session d"]);
    expect(announced()).toBe("Session x put back.");
  });

  it("sorts after a drag that is put back", () => {
    const { row, titles, setSessions } = renderSidebar({ sessions: mixed() });
    press(row("s1"), 100);
    vi.advanceTimersByTime(LONG_PRESS_MS);
    setSessions(patch("s5", { status: "running", position: -1 }));
    fireEvent.keyDown(window, { key: "Escape" });
    fireEvent.pointerUp(window, at(100));
    expect(titles("Feresa")[0]).toBe("Session s5");
  });
});

describe("moving from the keyboard", () => {
  it("moves the focused row with Alt+Up and Alt+Down and says where it went", () => {
    const { row, calls, titles, announced } = renderSidebar();
    row("s2").focus();
    fireEvent.keyDown(row("s2"), { key: "ArrowUp", altKey: true });
    expect(calls.sessions).toHaveBeenLastCalledWith(["s2", "s1", "s3"]);
    expect(titles("Feresa")).toEqual(["Session s2", "Session s1", "Session s3"]);
    expect(announced()).toBe("Session s2: 1 of 3.");
    expect(document.activeElement).toBe(row("s2"));

    fireEvent.keyDown(row("s2"), { key: "ArrowUp", altKey: true });
    expect(calls.sessions).toHaveBeenCalledTimes(1);
    expect(announced()).toBe("Session s2 is already first.");

    fireEvent.keyDown(row("s2"), { key: "ArrowDown", altKey: true });
    fireEvent.keyDown(row("s2"), { key: "ArrowDown", altKey: true });
    expect(titles("Feresa")).toEqual(["Session s1", "Session s3", "Session s2"]);
    expect(row("s2").getAttribute("aria-keyshortcuts")).toBe("Alt+ArrowUp Alt+ArrowDown");
  });

  it("says the same words again when the same move is refused twice", () => {
    const { row, announced } = renderSidebar();
    fireEvent.keyDown(row("s1"), { key: "ArrowUp", altKey: true });
    expect(announced()).toBe("Session s1 is already first.");
    fireEvent.keyDown(row("s1"), { key: "ArrowUp", altKey: true });
    expect(announced()).toBe("");
    vi.advanceTimersByTime(100);
    expect(announced()).toBe("Session s1 is already first.");
  });

  it("never moves a project from a session row that cannot move", () => {
    const { row, calls } = renderSidebar({ fixedSessions: true });
    const keys = fireEvent.keyDown(row("s1"), { key: "ArrowDown", altKey: true });
    expect(keys).toBe(true);
    expect(calls.projects).not.toHaveBeenCalled();
  });

  it("leaves a plain arrow key alone", () => {
    const { row, calls } = renderSidebar();
    const plain = fireEvent.keyDown(row("s2"), { key: "ArrowUp" });
    expect(plain).toBe(true);
    expect(calls.sessions).not.toHaveBeenCalled();
  });

  it("moves a project from its folder row", () => {
    const { folder, calls, announced, view } = renderSidebar();
    fireEvent.keyDown(folder("Feresa"), { key: "ArrowDown", altKey: true });
    expect(calls.projects).toHaveBeenCalledExactlyOnceWith(["p2", "p1"]);
    expect(announced()).toBe("Feresa: 2 of 2.");
    expect(view.getAllByRole("heading").map((h) => h.querySelector(".sidebar-section-name")!.textContent)).toEqual([
      "Lockbox",
      "Feresa",
    ]);
  });
});

describe("dragging a project", () => {
  it("lifts the whole folder with its sessions from a long press on its row", () => {
    const { folder, calls, view } = renderSidebar();
    const section = folder("Feresa").closest("section")!;
    press(folder("Feresa"), 20);
    vi.advanceTimersByTime(LONG_PRESS_MS);
    expect(section.hasAttribute("data-held")).toBe(true);
    moveTo(20 + 25);
    release(folder("Feresa"), 45);
    expect(calls.projects).toHaveBeenCalledExactlyOnceWith(["p2", "p1"]);
    // The press that lifted it does not also fold it.
    expect(calls.collapse).not.toHaveBeenCalled();
    expect(view.getAllByRole("heading")[1]!.textContent).toContain("Feresa");
  });

  it("never lifts from the + or … buttons", () => {
    const { view, calls } = renderSidebar();
    const add = view.getByRole("button", { name: "New session in Feresa" });
    press(add, 20);
    vi.advanceTimersByTime(LONG_PRESS_MS * 2);
    expect(add.closest("section")!.hasAttribute("data-held")).toBe(false);
    fireEvent.pointerUp(window, at(20));
    expect(calls.projects).not.toHaveBeenCalled();
  });
});

describe("folding a project", () => {
  it("folds and unfolds its sessions from a click on its folder row", () => {
    const { folder, calls, view } = renderSidebar();
    const toggle = folder("Feresa");
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    const rows = view.getByRole("listbox", { name: /^Feresa/ });
    expect(toggle.getAttribute("aria-controls")).toBe(rows.id);

    fireEvent.click(toggle);
    expect(calls.collapse).toHaveBeenLastCalledWith("p1", true);
    expect(folder("Feresa").getAttribute("aria-expanded")).toBe("false");
    const fold = rows.parentElement!;
    expect(fold.hasAttribute("data-open")).toBe(false);
    expect(fold.inert).toBe(true);
    // The count stays.
    expect(within(folder("Feresa")).getByText("3")).toBeTruthy();

    fireEvent.click(folder("Feresa"));
    expect(calls.collapse).toHaveBeenLastCalledWith("p1", false);
    expect(fold.hasAttribute("data-open")).toBe(true);
    expect(fold.inert).toBe(false);
  });

  it("is clipped while it eases, and only then", () => {
    const { folder, view } = renderSidebar();
    const fold = view.getByRole("listbox", { name: /^Feresa/ }).parentElement!;
    expect(fold.hasAttribute("data-moving")).toBe(false);
    fireEvent.click(folder("Feresa"));
    expect(fold.hasAttribute("data-moving")).toBe(true);
    vi.advanceTimersByTime(420);
    expect(fold.hasAttribute("data-moving")).toBe(false);
  });

  it("shows on the folded row what its sessions would have shown", () => {
    const { folder, view } = renderSidebar({
      projects: [
        project("p1", "Feresa", { collapsed: true }),
        project("p2", "Lockbox", { position: 1, collapsed: true }),
        project("p3", "Kazumi", { position: 2, collapsed: true }),
      ],
      sessions: [
        session("s1", "p1", 0, { status: "running" }),
        session("s2", "p1", 1, { status: "needs_you" }),
        session("s3", "p1", 2),
        session("s4", "p2", 3),
        session("s5", "p3", 4),
      ],
      selected: "s3",
      unread: ["s1", "s5"],
    });
    const feresa = folder("Feresa");
    const mark = within(feresa).getByRole("img");
    expect(mark.getAttribute("aria-label")).toBe("A session needs you, unread");
    expect(mark.classList.contains("status-mark-needs_you")).toBe(true);
    expect(feresa.closest("section")!.classList.contains("sidebar-folder-current")).toBe(true);

    const lockbox = folder("Lockbox");
    expect(within(lockbox).queryByRole("img")).toBeNull();
    expect(lockbox.closest("section")!.classList.contains("sidebar-folder-current")).toBe(false);
    within(folder("Kazumi")).getByRole("img", { name: "A session finished, unread" });

    // Unfolded, the rows say it themselves.
    fireEvent.click(feresa);
    expect(within(folder("Feresa")).queryByRole("img")).toBeNull();
    expect(view.getByRole("button", { name: /^Feresa/ }).closest("section")!.classList.contains("sidebar-folder-current")).toBe(false);
  });

  it("says on the folded row that one waits only when none runs, and keeps the project's own icon", () => {
    const icon = "data:image/png;base64,AAAA";
    const waiting = { until_ms: Date.now() + 60_000 };
    const { folder } = renderSidebar({
      projects: [project("p1", "Feresa", { collapsed: true, icon }), project("p2", "Lockbox", { position: 1, collapsed: true })],
      sessions: [
        session("s1", "p1", 0, { waiting, status: "running" }),
        session("s2", "p1", 1),
        session("s3", "p2", 2, { waiting }),
        session("s4", "p2", 3, { status: "running" }),
      ],
      unread: ["s2"],
    });
    within(folder("Feresa")).getByRole("img", { name: "A session is waiting, unread" });
    expect(folder("Feresa").querySelector<HTMLImageElement>(".project-icon")!.src).toBe(icon);
    expect(folder("Feresa").querySelector(".sidebar-folder .icon")).toBeNull();
    within(folder("Lockbox")).getByRole("img", { name: "A session is running" });
    expect(folder("Lockbox").querySelector(".sidebar-folder .icon")).not.toBeNull();
  });

  it("drags a folded project as one row", () => {
    const { folder, calls } = renderSidebar({
      projects: [project("p1", "Feresa", { collapsed: true }), project("p2", "Lockbox", { position: 1 })],
    });
    press(folder("Feresa"), 20);
    vi.advanceTimersByTime(LONG_PRESS_MS);
    moveTo(20 + 25);
    release(folder("Feresa"), 45);
    expect(calls.projects).toHaveBeenCalledExactlyOnceWith(["p2", "p1"]);
    expect(calls.collapse).not.toHaveBeenCalled();
  });
});
