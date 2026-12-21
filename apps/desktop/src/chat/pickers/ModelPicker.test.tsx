import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import { chatMeta } from "../../dev/chatFixtures";
import type { ThreadMeta } from "../../protocol/ThreadMeta";
import { ModelPicker } from "./ModelPicker";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

function show(meta: ThreadMeta = chatMeta()) {
  const onModel = vi.fn();
  const view = render(() => <ModelPicker meta={meta} agent="claude" onModel={onModel} />);
  fireEvent.click(view.getByRole("button", { name: /^Model: / }));
  const list = within(view.getByRole("menu", { name: "Model" }));
  const row = (name: string) => list.getByRole("menuitemradio", { name }).closest<HTMLElement>(".popover-row")!;
  const side = () => view.queryByRole("menu", { name: "Effort" });
  const efforts = () => within(side()!).getAllByRole("menuitemradio").map((e) => [e.textContent, e.getAttribute("aria-checked")]);
  return { view, list, row, side, efforts, onModel };
}

/** Lays out a box at fixed coordinates, as jsdom has no layout of its own. */
function at(el: Element, left: number, top: number, width: number, height: number) {
  vi.spyOn(el, "getBoundingClientRect").mockReturnValue(new DOMRect(left, top, width, height));
}

describe("model picker", () => {
  it("the_chip_reads_the_model_and_effort_with_no_down_chevron", () => {
    const view = render(() => <ModelPicker meta={chatMeta()} agent="claude" onModel={() => {}} />);
    const chip = view.getByRole("button", { name: "Model: Opus High" });
    expect(chip.textContent).toBe("Opus High");
    expect(chip.querySelectorAll("svg")).toHaveLength(1);
    expect(chip.querySelector(".claude-mark")).not.toBeNull();
  });

  it("lists_the_models_only_with_the_chosen_one_ticked", () => {
    const { list, view } = show();
    expect(list.getAllByRole("menuitemradio").map((item) => item.textContent)).toEqual(["Opus", "Sonnet", "Haiku"]);
    expect(view.queryByRole("group", { name: "Effort" })).toBeNull();
    expect(list.getByRole("menuitemradio", { name: "Opus" }).getAttribute("aria-checked")).toBe("true");
    expect(list.getByRole("menuitemradio", { name: "Opus" }).querySelector("svg")).not.toBeNull();
    expect(list.getByRole("menuitemradio", { name: "Sonnet" }).querySelector("svg")).toBeNull();
    // No row shows a chevron until it is highlighted.
    expect(list.queryByRole("menuitem", { name: "Effort" })).toBeNull();
  });

  it("only_the_highlighted_row_shows_its_chevron_and_its_efforts_follow_at_once", () => {
    const { list, row, side, efforts } = show();
    const chevron = (name: string) => within(row(name)).queryByRole("menuitem", { name: "Effort" });
    fireEvent.pointerEnter(row("Sonnet"));
    expect(chevron("Sonnet")).toBeTruthy();
    expect(chevron("Opus")).toBeNull();
    // The chosen model keeps its tick while another row is highlighted.
    expect(list.getByRole("menuitemradio", { name: "Opus" }).querySelector("svg")).not.toBeNull();
    // Sonnet takes no High, so nothing is marked for it.
    expect(efforts()).toEqual([
      ["Low", "false"],
      ["Medium", "false"],
    ]);

    // The chevron and the side list leave Sonnet as the pointer reaches Opus.
    fireEvent.pointerEnter(row("Opus"));
    expect(chevron("Opus")).toBeTruthy();
    expect(chevron("Sonnet")).toBeNull();
    expect(efforts()).toEqual([
      ["Low", "false"],
      ["Medium", "false"],
      ["High", "true"],
    ]);

    // Crossing into the side list, or out of the menu, keeps the row whose list is open lit.
    fireEvent.pointerLeave(list.getByRole("menuitemradio", { name: "Opus" }).closest(".popover")!);
    expect(chevron("Opus")).toBeTruthy();
    fireEvent.pointerEnter(side()!);
    expect(chevron("Opus")).toBeTruthy();

    // A model with no effort levels shows no chevron and closes the side list.
    fireEvent.pointerEnter(row("Haiku"));
    expect(within(row("Haiku")).queryByRole("menuitem", { name: "Effort" })).toBeNull();
    expect(chevron("Opus")).toBeNull();
    expect(side()).toBeNull();
  });

  it("every_row_with_efforts_keeps_room_for_its_chevron_so_the_menu_never_changes_width", () => {
    const { row } = show();
    const room = () =>
      ["Opus", "Sonnet", "Haiku"].map((name) => {
        const sub = row(name).querySelector<HTMLElement>(".popover-sub");
        return sub === null ? "none" : sub.style.visibility === "hidden" ? "kept" : "shown";
      });
    expect(room()).toEqual(["kept", "kept", "none"]);
    fireEvent.pointerEnter(row("Opus"));
    expect(room()).toEqual(["shown", "kept", "none"]);
    fireEvent.pointerEnter(row("Sonnet"));
    expect(room()).toEqual(["kept", "shown", "none"]);
    fireEvent.pointerEnter(row("Haiku"));
    expect(room()).toEqual(["kept", "kept", "none"]);
  });

  it("an_effort_picks_its_model_and_effort_in_one_go", () => {
    const { row, side, onModel, view } = show();
    fireEvent.pointerEnter(row("Sonnet"));
    fireEvent.click(within(row("Sonnet")).getByRole("menuitem", { name: "Effort" }));
    fireEvent.click(within(side()!).getByRole("menuitemradio", { name: "Low" }));
    expect(onModel.mock.calls).toEqual([["sonnet", "low"]]);
    expect(view.queryByRole("menu", { name: "Model" })).toBeNull();
  });

  it("a_click_on_a_model_still_picks_it_alone", () => {
    const { list, onModel, view } = show();
    fireEvent.click(list.getByRole("menuitemradio", { name: "Sonnet" }));
    expect(onModel.mock.calls).toEqual([["sonnet", "high"]]);
    expect(view.queryByRole("menu", { name: "Model" })).toBeNull();
  });

  it("arrow_keys_open_and_close_the_efforts", () => {
    const { list, side, view } = show();
    const sonnet = list.getByRole("menuitemradio", { name: "Sonnet" });
    sonnet.focus();
    // Focus highlights the row, as the pointer does.
    expect(within(sonnet.closest<HTMLElement>(".popover-row")!).getByRole("menuitem", { name: "Effort" })).toBeTruthy();
    fireEvent.keyDown(sonnet, { key: "ArrowRight" });
    const efforts = within(side()!);
    expect(document.activeElement).toBe(efforts.getByRole("menuitemradio", { name: "Low" }));
    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
    expect(document.activeElement).toBe(efforts.getByRole("menuitemradio", { name: "Medium" }));
    fireEvent.keyDown(document.activeElement!, { key: "ArrowUp" });
    expect(document.activeElement).toBe(efforts.getByRole("menuitemradio", { name: "Low" }));

    fireEvent.keyDown(document.activeElement!, { key: "ArrowLeft" });
    expect(side()).toBeNull();
    expect(document.activeElement).toBe(sonnet);

    const opus = list.getByRole("menuitemradio", { name: "Opus" });
    opus.focus();
    fireEvent.keyDown(opus, { key: "ArrowRight" });
    expect(document.activeElement).toBe(within(side()!).getByRole("menuitemradio", { name: "High" }));
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(side()).toBeNull();
    // Escape in the side list closes it alone; the models stay open.
    expect(view.getByRole("menu", { name: "Model" })).toBeTruthy();
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(view.queryByRole("menu", { name: "Model" })).toBeNull();

    fireEvent.click(view.getByRole("button", { name: /^Model: / }));
    const haiku = within(view.getByRole("menu", { name: "Model" })).getByRole("menuitemradio", { name: "Haiku" });
    fireEvent.keyDown(haiku, { key: "ArrowRight" });
    expect(side()).toBeNull();
  });

  it("the_efforts_open_on_the_left_when_the_right_has_no_room", () => {
    const { row, side, view } = show();
    const picker = view.container.querySelector(".picker")!;
    vi.spyOn(window, "innerWidth", "get").mockReturnValue(1000);
    vi.spyOn(window, "innerHeight", "get").mockReturnValue(800);
    at(picker, 700, 700, 200, 30);
    at(view.getByRole("menu", { name: "Model" }), 680, 500, 220, 190);
    at(row("Opus"), 686, 540, 208, 34);
    const proto = HTMLDivElement.prototype;
    const box = proto.getBoundingClientRect;
    vi.spyOn(proto, "getBoundingClientRect").mockImplementation(function (this: HTMLDivElement) {
      return this.classList.contains("popover-side") ? new DOMRect(0, 0, 160, 150) : box.call(this);
    });
    fireEvent.pointerEnter(row("Opus"));
    fireEvent.click(within(row("Opus")).getByRole("menuitem", { name: "Effort" }));
    const menu = side()!;
    // 680 - 4 - 160 = 516 in the window, 516 - 700 against the picker.
    expect(menu.style.left).toBe("-184px");
    expect(Number.parseInt(menu.style.top, 10)).toBeLessThanOrEqual(540 - 700);
  });

  it("the_efforts_follow_each_model_as_the_meta_changes", () => {
    const [meta, setMeta] = createSignal(chatMeta());
    const onModel = vi.fn();
    const view = render(() => <ModelPicker meta={meta()} agent="claude" onModel={onModel} />);
    fireEvent.click(view.getByRole("button", { name: /^Model: / }));
    setMeta({ ...chatMeta(), model: "haiku", efforts: [{ id: "low", label: "Low" }], effort: "low" });
    const list = within(view.getByRole("menu", { name: "Model" }));
    const haiku = list.getByRole("menuitemradio", { name: "Haiku" });
    haiku.focus();
    fireEvent.keyDown(haiku, { key: "ArrowRight" });
    const efforts = within(view.getByRole("menu", { name: "Effort" }));
    expect(efforts.getAllByRole("menuitemradio").map((item) => [item.textContent, item.getAttribute("aria-checked")])).toEqual([
      ["Low", "true"],
    ]);
    fireEvent.click(efforts.getByRole("menuitemradio", { name: "Low" }));
    expect(onModel).toHaveBeenCalledWith("haiku", "low");
  });

  it("offers_no_agent_choice_in_a_chat", () => {
    const { view } = show();
    expect(view.queryByRole("group", { name: "Agent" })).toBeNull();
  });

  it("before_a_session_the_agents_sit_above_the_models_with_codex_shut", () => {
    const onPick = vi.fn();
    const view = render(() => (
      <ModelPicker meta={chatMeta()} agent="claude" agentPick={{ ready: ["claude"], onPick }} onModel={() => {}} />
    ));
    fireEvent.click(view.getByRole("button", { name: /^Model: / }));
    const menu = view.getByRole("menu", { name: "Model" });
    expect([...menu.querySelectorAll(".popover-header")].map((h) => h.textContent)).toEqual(["Agent", "Model"]);
    const agents = within(view.getByRole("group", { name: "Agent" }));
    expect(agents.getAllByRole("menuitemradio").map((i) => [i.textContent, i.getAttribute("aria-checked")])).toEqual([
      ["Claude", "true"],
      ["Codex", "false"],
    ]);
    expect(agents.getByRole("menuitemradio", { name: "Codex" }).hasAttribute("disabled")).toBe(true);
    // Only one row is lit, and an agent row opens no side list.
    const claude = agents.getByRole("menuitemradio", { name: "Claude" }).closest<HTMLElement>(".popover-row")!;
    fireEvent.pointerEnter(claude);
    expect(view.queryByRole("menuitem", { name: "Effort" })).toBeNull();
    expect(view.queryByRole("menu", { name: "Effort" })).toBeNull();

    fireEvent.click(agents.getByRole("menuitemradio", { name: "Claude" }));
    expect(onPick).toHaveBeenCalledWith("claude");
  });

  it("the_chip_icon_follows_the_agent", () => {
    const view = render(() => <ModelPicker meta={chatMeta()} agent="codex" onModel={() => {}} />);
    const chip = view.getByRole("button", { name: /^Model: / });
    expect(chip.querySelector(".claude-mark")).toBeNull();
    expect(chip.querySelectorAll("svg")).toHaveLength(1);
  });
});
