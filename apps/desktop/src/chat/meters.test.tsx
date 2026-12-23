import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import { type Connection, ConnectionContext } from "../client/connection";
import type { ContextReport } from "../protocol/ContextReport";
import type { RateLimit } from "../protocol/RateLimit";
import type { Thread } from "../protocol/Thread";
import type { ThreadMeta } from "../protocol/ThreadMeta";
import { keepLimits, Meters } from "./Meters";

afterEach(cleanup);

const baseMeta: ThreadMeta = { models: [], efforts: [], modes: [], slash_commands: [], rate_limits: [], mcp_servers: [] };
const context = { context: { used_tokens: 100_000, max_tokens: 1_000_000 }, compact_at: 400_000 };
const weekly: RateLimit = { label: "Weekly limit", used_percent: 42.4, resets_ms: new Date(2026, 0, 3, 9).getTime() };

function show(first: Partial<ThreadMeta>, options: { limits?: RateLimit[]; request?: () => Promise<ContextReport> } = {}) {
  const [meta, setMeta] = createSignal<ThreadMeta>({ ...baseMeta, ...first });
  const request = vi.fn(options.request ?? (async () => ({ used: 0, categories: [], breakdown: [] })));
  const store = { thread: () => ({ id: "t" }) as Thread, meta };
  const view = render(() => (
    <ConnectionContext.Provider value={{ request } as unknown as Connection}>
      <Meters store={store} limits={options.limits} />
      <button type="button">Outside</button>
    </ConnectionContext.Provider>
  ));
  const meters = () => [...view.container.querySelectorAll(".meter")];
  return { ...view, request, meters, setMeta: (next: Partial<ThreadMeta>) => setMeta({ ...baseMeta, ...next }) };
}

const width = (meter?: Element) => meter?.querySelector<HTMLElement>(".meter-bar i")?.style.width;

describe("meters", () => {
  it("shows_the_context_then_each_reported_limit", () => {
    const view = show({ ...context, rate_limits: [weekly] });
    expect(view.meters().map((m) => m.textContent)).toEqual(["100k / 400k", "Week 42%"]);
    expect(view.meters().map(width)).toEqual(["25%", "42.4%"]);
    view.setMeta({ ...context, rate_limits: [{ label: "5-hour limit", used_percent: 38 }, weekly] });
    expect(view.meters().map((m) => m.textContent)).toEqual(["100k / 400k", "5h 38%", "Week 42%"]);
  });

  it("shows_nothing_that_is_not_reported", () => {
    const view = show({
      rate_limits: [
        { label: "seven day overage included", used_percent: 25 },
        { label: "Weekly limit, Opus", used_percent: 10 },
      ],
    });
    expect(view.meters()).toEqual([]);
    expect(view.container.querySelector(".composer-where-sep")).toBeNull();
  });

  it("the_accounts_limits_go_before_the_chats_own", () => {
    const view = show({ rate_limits: [] }, { limits: [weekly] });
    expect(view.meters().map((m) => m.textContent)).toEqual(["Week 42%"]);
  });

  it("the_context_opens_to_what_uses_it_and_asks_again_each_time", async () => {
    let answer!: (report: ContextReport) => void;
    const view = show(context, { request: () => new Promise((resolve) => (answer = resolve)) });
    const button = view.getByRole("button", { name: "Context: 100k / 400k" });
    fireEvent.click(button);
    const details = within(view.getByRole("dialog", { name: "Context" }));
    details.getByText("Context: 100k of 400k tokens");
    details.getByText("25%");
    details.getByText("Reading the context…");
    expect(view.request).toHaveBeenCalledWith("thread.context", { thread_id: "t" });
    answer({
      used: 100_000,
      compact_at: 400_000,
      categories: [
        { name: "System tools", tokens: 12_000 },
        { name: "Messages", tokens: 80_000 },
      ],
      breakdown: [{ name: "Tool results", tokens: 50_000 }],
    });
    const uses = within(await details.findByRole("list", { name: "What uses it" }));
    expect(uses.getAllByRole("listitem").map((row) => row.textContent)).toEqual(["Messages80k", "System tools12k"]);
    within(details.getByRole("list", { name: "Messages" })).getByText("Tool results");
    expect(details.queryByText("Reading the context…")).toBeNull();

    fireEvent.click(button);
    expect(view.queryByRole("dialog")).toBeNull();
    fireEvent.click(button);
    expect(view.request).toHaveBeenCalledTimes(2);
  });

  it("a_context_that_cannot_be_read_says_why", async () => {
    const view = show(context, { request: () => Promise.reject(new Error("The core is away.")) });
    fireEvent.click(view.getByRole("button", { name: /Context/ }));
    await view.findByText("The core is away.");
  });

  it("a_limit_opens_to_its_name_and_reset", () => {
    const view = show({ ...context, rate_limits: [weekly] });
    fireEvent.click(view.getByRole("button", { name: "Week 42%" }));
    const details = within(view.getByRole("dialog", { name: "Weekly limit" }));
    details.getByText("Claude · Weekly limit: 42%");
    details.getByText(/^Resets .*9:00/);
    expect(view.request).not.toHaveBeenCalled();
  });

  it("escape_a_click_outside_and_another_meter_close_the_details", () => {
    const view = show({ ...context, rate_limits: [weekly] });
    const week = view.getByRole("button", { name: "Week 42%" });
    fireEvent.click(week);
    fireEvent.click(view.getByRole("button", { name: /Context/ }));
    expect(view.getAllByRole("dialog").map((d) => d.getAttribute("aria-label"))).toEqual(["Context"]);
    fireEvent.pointerDown(view.getByRole("dialog"));
    expect(view.queryByRole("dialog")).not.toBeNull();
    fireEvent.pointerDown(view.getByRole("button", { name: "Outside" }));
    expect(view.queryByRole("dialog")).toBeNull();

    fireEvent.click(week);
    const outer = vi.fn();
    view.container.addEventListener("keydown", outer);
    fireEvent.keyDown(view.getByRole("dialog"), { key: "Escape" });
    expect(view.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(week);
  });
});

describe("account limits", () => {
  it("a_report_with_only_other_windows_keeps_the_saved_limits", () => {
    const saved = [
      { label: "5-hour limit", used_percent: 20 },
      { label: "Weekly limit", used_percent: 40 },
    ];
    expect(keepLimits(saved, [{ label: "seven day overage included", used_percent: 25 }])).toBe(saved);
    expect(keepLimits(saved, [])).toBe(saved);
    expect(
      keepLimits(saved, [
        { label: "Weekly limit", used_percent: 41 },
        { label: "seven day overage included", used_percent: 25 },
      ]),
    ).toEqual([{ label: "Weekly limit", used_percent: 41 }]);
    expect(keepLimits(undefined, [{ label: "seven day overage included", used_percent: 25 }])).toBeUndefined();
  });
});
