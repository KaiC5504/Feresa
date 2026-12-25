import { fireEvent, render } from "@solidjs/testing-library";
import { describe, expect, it, vi } from "vitest";
import { Menu, type MenuEntry } from "./Menu";

function open() {
  const picked = vi.fn();
  const onClose = vi.fn();
  const one = (label: string): MenuEntry => ({ label, onSelect: () => picked(label) });
  const entries = [one("Chat"), { line: true } as const, { label: "SSH hosts", entries: [one("vps"), one("backup-box")] }];
  const view = render(() => <Menu at={{ x: 0, y: 0 }} label="New tab" entries={entries} onClose={onClose} />);
  const item = (name: string) => view.getByRole("menuitem", { name });
  const hosts = () => view.queryByRole("menu", { name: "SSH hosts" });
  return { picked, onClose, item, hosts };
}

describe("a list beside a menu entry", () => {
  it("opens_under_the_pointer_and_a_pick_closes_the_menu", () => {
    const { picked, onClose, item, hosts } = open();
    expect(hosts()).toBeNull();
    fireEvent.pointerEnter(item("SSH hosts"));
    expect(hosts()).not.toBeNull();
    fireEvent.pointerDown(item("vps"));
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.click(item("vps"));
    expect(picked).toHaveBeenCalledExactlyOnceWith("vps");
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("closes_once_the_pointer_stays_on_another_entry_but_not_on_the_way_to_it", () => {
    vi.useFakeTimers();
    try {
      const { item, hosts } = open();
      fireEvent.pointerEnter(item("SSH hosts"));
      fireEvent.pointerEnter(item("Chat"));
      fireEvent.pointerEnter(hosts()!);
      vi.runAllTimers();
      expect(hosts()).not.toBeNull();
      fireEvent.pointerEnter(item("Chat"));
      vi.runAllTimers();
      expect(hosts()).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("is_reached_and_left_with_the_arrow_keys", () => {
    const { item, hosts } = open();
    const press = (key: string) => fireEvent.keyDown(document.activeElement!, { key });
    press("ArrowDown");
    expect(document.activeElement).toBe(item("SSH hosts"));
    press("ArrowRight");
    expect(document.activeElement).toBe(item("vps"));
    press("ArrowDown");
    expect(document.activeElement).toBe(item("backup-box"));
    press("ArrowLeft");
    expect(document.activeElement).toBe(item("SSH hosts"));
    expect(hosts()).toBeNull();
  });
});
