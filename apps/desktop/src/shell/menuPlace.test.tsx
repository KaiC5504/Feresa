import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Sidebar } from "./Sidebar";
import { TabStrip } from "./TabStrip";

beforeEach(() => {
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue(DOMRect.fromRect({ x: 100, y: 200, width: 50, height: 30 }));
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function openTabs() {
  const onMenu = vi.fn();
  const view = render(() => <TabStrip tabs={[{ id: "t1", label: "Typing lag" }]} onSelect={() => {}} onClose={() => {}} onMenu={onMenu} />);
  return { onMenu, tab: view.getByRole("tab", { name: /Typing lag/ }) };
}

function openSidebar() {
  const onSessionMenu = vi.fn();
  const session = {
    id: "s1",
    project_id: "p1",
    title: "Typing lag",
    workdir: "D:\\one",
    pinned: false,
    archived: false,
    unread: false,
    status: "idle" as const,
    position: 0,
    created_ms: 0,
    updated_ms: Date.now(),
  };
  const project = { id: "p1", name: "One", path: "D:\\one", is_git: true, position: 0, collapsed: false, created_ms: 0 };
  const view = render(() => (
    <Sidebar projects={[project]} sessions={[session]} onSelect={() => {}} onNewSession={() => {}} onSessionMenu={onSessionMenu} />
  ));
  return { onSessionMenu, row: view.getByRole("option", { name: /Typing lag/ }) };
}

describe("a context menu", () => {
  it("opens_at_the_pointer", () => {
    const { onMenu, tab } = openTabs();
    fireEvent.contextMenu(tab, { clientX: 7, clientY: 9 });
    expect(onMenu).toHaveBeenCalledWith("t1", { x: 7, y: 9 });
    const { onSessionMenu, row } = openSidebar();
    fireEvent.contextMenu(row, { clientX: 0, clientY: 9 });
    expect(onSessionMenu).toHaveBeenCalledWith("s1", { x: 0, y: 9 });
  });

  it("opens_below_its_tab_or_row_when_the_menu_key_asks_for_it", () => {
    const { onMenu, tab } = openTabs();
    fireEvent.contextMenu(tab, { clientX: 0, clientY: 0 });
    expect(onMenu).toHaveBeenCalledWith("t1", { x: 100, y: 234 });
    const { onSessionMenu, row } = openSidebar();
    fireEvent.contextMenu(row, { clientX: 0, clientY: 0 });
    expect(onSessionMenu).toHaveBeenCalledWith("s1", { x: 112, y: 230 });
  });
});
