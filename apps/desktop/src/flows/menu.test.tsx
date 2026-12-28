import { fireEvent, render } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { GroupMenu } from "./GroupMenu";
import { Menu, type MenuEntry } from "./Menu";

function open() {
  const picked = vi.fn();
  const onClose = vi.fn();
  const one = (label: string): MenuEntry => ({ label, onSelect: () => picked(label) });
  const groups = [
    { label: "New", icon: "plus" as const, entries: [one("Chat"), one("Terminal")] },
    { label: "Apps", icon: "gamepad" as const, entries: [one("Simulator")] },
    { label: "Devices", icon: "laptop" as const, entries: [{ heading: "SSH" }, one("vps"), one("backup-box")] },
  ];
  const view = render(() => <GroupMenu at={{ x: 0, y: 0 }} label="New tab" groups={groups} onClose={onClose} />);
  const item = (name: string) => view.getByRole("menuitem", { name });
  return {
    picked,
    onClose,
    item,
    /** The group whose entries show, as the menu says it and as the pane is named. */
    shown: () => {
      const name = view.getByRole("group").getAttribute("aria-label")!;
      expect(view.getAllByRole("menuitem", { expanded: true })).toEqual([item(name)]);
      return name;
    },
    press: (key: string) => fireEvent.keyDown(document.activeElement!, { key }),
    enter: (name: string, clientX: number) => {
      fireEvent.pointerEnter(item(name), { clientX });
      fireEvent.pointerMove(item(name), { clientX });
    },
  };
}

describe("a menu whose entries come late", () => {
  afterEach(() => void vi.restoreAllMocks());

  it("is_placed_again_takes_the_keyboard_and_keeps_it_when_the_entries_are_drawn_anew", () => {
    const ROW = 30;
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      return new DOMRect(0, 0, 200, ROW * this.querySelectorAll("[role=menuitem]").length);
    });
    const [entries, setEntries] = createSignal<MenuEntry[]>([]);
    const onClose = vi.fn();
    const y = innerHeight - 100;
    const view = render(() => (
      <>
        <button type="button">Opener</button>
        <Menu at={{ x: 0, y, above: y - 40 }} label="Late" entries={entries()} note="Loading" onClose={onClose} />
      </>
    ));
    const menu = view.getByRole("menu");
    const at = () => document.activeElement?.textContent;
    expect(document.activeElement).toBe(menu);
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(onClose).toHaveBeenCalledOnce();

    const named = (...labels: string[]) => labels.map((label): MenuEntry => ({ label, onSelect: () => {} }));
    setEntries(named("a", "b", "c", "d"));
    expect(at()).toBe("a");
    expect(menu.style.top).toBe(`${y - 40 - 4 * ROW}px`);
    fireEvent.keyDown(document.activeElement!, { key: "End" });
    setEntries(named("d", "c", "b", "a"));
    expect(at()).toBe("d");
    setEntries(named("x", "y"));
    expect(at()).toBe("x");
    expect(menu.style.top).toBe(`${y}px`);
  });
});

describe("a menu in two columns", () => {
  it("starts_on_the_first_entry_of_the_first_group", () => {
    const { picked, onClose, item, shown } = open();
    expect(shown()).toBe("New");
    expect(document.activeElement).toBe(item("Chat"));
    fireEvent.click(item("Chat"));
    expect(picked).toHaveBeenCalledExactlyOnceWith("Chat");
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("is_walked_with_the_keys", () => {
    const { item, shown, press, onClose, picked } = open();
    const at = (name: string) => expect(document.activeElement).toBe(item(name));
    press("ArrowDown");
    at("Terminal");
    press("ArrowRight");
    at("Terminal");
    press("ArrowLeft");
    at("New");
    press("ArrowLeft");
    at("New");
    press("ArrowDown");
    at("Apps");
    expect(shown()).toBe("Apps");
    press("End");
    at("Devices");
    expect(shown()).toBe("Devices");
    press("ArrowRight");
    at("vps");
    press("ArrowUp");
    at("backup-box");
    press("Home");
    at("vps");
    press("ArrowLeft");
    at("Devices");
    // The click that Enter makes.
    fireEvent.click(item("Devices"), { detail: 0 });
    at("vps");
    expect(onClose).not.toHaveBeenCalled();
    press("Escape");
    expect(onClose).toHaveBeenCalledOnce();
    expect(picked).not.toHaveBeenCalled();
  });

  it("closes_on_tab_and_on_a_press_outside_only", () => {
    const { item, press, onClose } = open();
    fireEvent.pointerDown(item("Apps"));
    fireEvent.pointerDown(item("Chat"));
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.pointerDown(document.body);
    expect(onClose).toHaveBeenCalledTimes(1);
    press("Tab");
    expect(onClose).toHaveBeenCalledTimes(2);
  });

  it("a_click_on_a_group_shows_it_and_leaves_the_focus_on_it", () => {
    const { item, shown } = open();
    fireEvent.click(item("Devices"), { detail: 1 });
    expect(shown()).toBe("Devices");
    expect(document.activeElement).toBe(item("Devices"));
  });

  describe("under the pointer", () => {
    beforeEach(() => void vi.useFakeTimers());
    afterEach(() => void vi.useRealTimers());

    it("shows_a_group_at_once_when_the_pointer_goes_up_or_down", () => {
      const { enter, shown } = open();
      enter("New", 40);
      enter("Apps", 44);
      expect(shown()).toBe("Apps");
      enter("Devices", 38);
      expect(shown()).toBe("Devices");
    });

    it("keeps_the_group_while_the_pointer_crosses_others_on_its_way_to_the_entries", () => {
      const { enter, item, shown } = open();
      enter("New", 100);
      fireEvent.pointerMove(item("New"), { clientX: 30 });
      enter("Apps", 60);
      vi.advanceTimersByTime(100);
      enter("Devices", 90);
      vi.advanceTimersByTime(100);
      expect(shown()).toBe("New");
      fireEvent.pointerLeave(item("Devices").parentElement!);
      vi.runAllTimers();
      expect(shown()).toBe("New");
    });

    it("shows_a_group_the_pointer_stays_on_after_all", () => {
      const { enter, shown } = open();
      enter("New", 30);
      enter("Apps", 60);
      expect(shown()).toBe("New");
      vi.runAllTimers();
      expect(shown()).toBe("Apps");
    });
  });
});
