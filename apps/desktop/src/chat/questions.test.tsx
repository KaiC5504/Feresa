import { cleanup, fireEvent, within } from "@solidjs/testing-library";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { RpcFailure } from "../client/connection";
import type { Decision } from "../protocol/Decision";
import type { QuestionPrompt } from "../protocol/QuestionPrompt";
import { makeItem, renderChat, stubLayout } from "./testing";

beforeAll(stubLayout);
beforeEach(() => {
  vi.useFakeTimers();
});
afterEach(() => {
  cleanup();
  localStorage.clear();
  vi.useRealTimers();
});

const settle = () => vi.advanceTimersByTimeAsync(16);
const wait = (ms: number) => vi.advanceTimersByTimeAsync(ms);

const one = (question: string, labels: string[], preview?: string): QuestionPrompt => ({
  header: "H",
  question,
  multi_select: false,
  options: labels.map((label) => ({ label, description: "", ...(preview === undefined ? {} : { preview }) })),
});
const any = (question: string, labels: string[]): QuestionPrompt => ({ ...one(question, labels), multi_select: true });
const asked = (prompts: QuestionPrompt[], state: Decision = "pending", answers?: string[][]) =>
  makeItem("q", { type: "question", state, prompts, ...(answers === undefined ? {} : { answers }) });

async function ask(...prompts: QuestionPrompt[]) {
  const view = renderChat({ items: [makeItem("a", { type: "assistant_text", text: "Hi", streaming: false }), asked(prompts)] });
  await settle();
  // Past the moment in which keys still count as typed in the message box.
  await wait(500);
  const card = () => within(view.getByRole("region", { name: "Claude is asking" }));
  const sent = () =>
    view.conn.calls.filter((c) => c.method === "thread.answer_question").map((c) => (c.params as { answers: unknown }).answers);
  const press = (key: string) => fireEvent.keyDown(document.activeElement ?? document.body, { key });
  return { ...view, card, sent, press };
}

describe("questions", () => {
  it("a_question_takes_the_message_boxs_place_until_it_is_answered", async () => {
    const t = await ask(one("Where?", ["Above", "Panel"]));
    expect(t.queryByRole("textbox", { name: "Message" })).toBeNull();
    expect(t.container.querySelector('[data-item-id="q"]')).toBeNull();
    fireEvent.click(t.card().getByRole("radio", { name: /Panel/ }));
    expect(t.sent()).toEqual([]);
    await wait(300);
    expect(t.sent()).toEqual([[["Panel"]]]);
    t.getByRole("textbox", { name: "Message" });
    const row = within(t.container.querySelector<HTMLElement>('[data-item-id="q"]')!);
    row.getByText("Answered");
    row.getByText("Panel");
    t.emit({ type: "upsert", item: asked([one("Where?", ["Above", "Panel"])], "allowed", [["Panel"]]) });
    await settle();
    row.getByText("Panel");
  });

  it("an_answered_question_shows_its_topic_and_answer_and_unfolds_the_question", async () => {
    const prompts = [{ ...one("Where should it go?", ["Above", "Panel"]), header: "Place" }, one("Which?", ["bug"])];
    const view = renderChat({ items: [asked(prompts, "allowed", [["Panel"], []])] });
    await settle();
    const topic = view.getByRole("button", { name: "Place" });
    view.getByText("Skipped");
    expect(view.queryByText("Where should it go?")).toBeNull();
    fireEvent.click(topic);
    view.getByText("Where should it go?");
    expect(topic.getAttribute("aria-expanded")).toBe("true");
    expect(view.queryByText("Which?")).toBeNull();

    getSelection()!.selectAllChildren(view.getByText("Panel"));
    fireEvent.click(view.getByText("Panel"));
    view.getByText("Where should it go?");
    getSelection()!.removeAllRanges();
    fireEvent.click(view.getByText("Panel"));
    expect(view.queryByText("Where should it go?")).toBeNull();
  });

  it("goes_through_several_by_itself_and_stops_at_the_ones_that_take_more_than_a_pick", async () => {
    const t = await ask(one("Where?", ["Above", "Panel"]), any("Which?", ["bug", "docs"]), one("How?", ["Bar", "Dots"], "[##--]"));
    t.card().getByText("1 of 3");
    t.press("2");
    await wait(300);
    t.card().getByText("Which?");
    const next = () => t.card().getByRole("button", { name: "Next" }) as HTMLButtonElement;
    expect(next().disabled).toBe(true);
    t.press("2");
    t.press("1");
    await wait(1000);
    t.card().getByText("Which?");
    expect(t.card().getAllByRole("checkbox").map((box) => box.getAttribute("aria-checked"))).toEqual(["true", "true"]);
    t.press("Enter");
    await settle();
    t.card().getByText("How?");
    t.press("1");
    await wait(1000);
    expect(t.sent()).toEqual([]);
    fireEvent.click(t.card().getByRole("button", { name: "Send answers" }));
    await settle();
    expect(t.sent()).toEqual([[["Panel"], ["bug", "docs"], ["Bar"]]]);
  });

  it("typing_an_answer_drops_the_pick_and_picking_drops_the_text", async () => {
    const t = await ask(one("Where?", ["Above", "Panel"], "x"), any("Which?", ["bug"]));
    const own = () => t.card().getByRole("textbox", { name: "Type your answer" }) as HTMLInputElement;
    const above = () => t.card().getByRole("radio", { name: /Above/ }).getAttribute("aria-checked");
    fireEvent.click(t.card().getByRole("radio", { name: /Above/ }));
    fireEvent.input(own(), { target: { value: "Both" } });
    expect(above()).toBe("false");
    fireEvent.click(t.card().getByRole("radio", { name: /Above/ }));
    expect([above(), own().value]).toEqual(["true", ""]);
    fireEvent.input(own(), { target: { value: "Both" } });
    own().focus();
    // A number typed in the answer is text.
    t.press("1");
    expect(above()).toBe("false");
    t.press("Enter");
    await settle();
    fireEvent.click(t.card().getByRole("checkbox", { name: /bug/ }));
    fireEvent.input(own(), { target: { value: "docs" } });
    fireEvent.click(t.card().getByRole("button", { name: "Send answers" }));
    await settle();
    expect(t.sent()).toEqual([[["Both"], ["bug", "docs"]]]);
  });

  it("back_and_skip_keep_and_drop_answers", async () => {
    const t = await ask(one("Where?", ["Above"]), one("How?", ["Bar"]));
    t.press("1");
    await wait(300);
    fireEvent.click(t.card().getByRole("button", { name: "Back" }));
    expect(t.card().getByRole("radio", { name: /Above/ }).getAttribute("aria-checked")).toBe("true");
    fireEvent.click(t.card().getByRole("button", { name: "Skip" }));
    t.card().getByText("How?");
    t.press("1");
    await wait(300);
    expect(t.sent()).toEqual([[[], ["Bar"]]]);
    within(t.container.querySelector<HTMLElement>('[data-item-id="q"]')!).getByText("Skipped");
  });

  it("escape_folds_it_over_the_message_box_and_its_bar_opens_it_again", async () => {
    const t = await ask(one("Where?", ["Above", "Panel"], "x"));
    t.press("2");
    t.press("Escape");
    await settle();
    expect(document.activeElement).toBe(t.getByRole("textbox", { name: "Message" }));
    expect(t.card().queryByRole("radio")).toBeNull();
    fireEvent.click(t.card().getByText("Where?"));
    await settle();
    expect(t.queryByRole("textbox", { name: "Message" })).toBeNull();
    expect(t.card().getByRole("radio", { name: /Panel/ }).getAttribute("aria-checked")).toBe("true");
  });

  it("answers_not_sent_yet_are_there_after_a_look_at_another_chat", async () => {
    const prompts = [one("Where?", ["Above", "Panel"], "x"), any("Which?", ["bug", "ui"])];
    const first = await ask(...prompts);
    first.press("2");
    first.press("Enter");
    await settle();
    fireEvent.click(first.card().getByRole("checkbox", { name: /ui/ }));
    first.unmount();

    const t = await ask(...prompts);
    t.card().getByText("2 of 2");
    expect(t.card().getByRole("checkbox", { name: /ui/ }).getAttribute("aria-checked")).toBe("true");
    fireEvent.click(t.card().getByRole("button", { name: "Send answers" }));
    await settle();
    expect(t.sent()).toEqual([[["Panel"], ["ui"]]]);
    expect(Object.keys(localStorage).filter((key) => key.includes("answers"))).toEqual([]);
  });

  it("closing_it_answers_nothing", async () => {
    const t = await ask(one("Where?", ["Above"], "x"), any("Which?", ["bug"]));
    t.press("1");
    fireEvent.click(t.card().getByRole("button", { name: "Close without answering" }));
    await settle();
    expect(t.sent()).toEqual([[[], []]]);
    t.getByText("You closed the questions without answering.");
    expect(document.activeElement).toBe(t.getByRole("textbox", { name: "Message" }));
  });

  it("an_answer_that_does_not_send_brings_the_card_back_with_it", async () => {
    const t = await ask(one("Where?", ["Above"], "x"));
    const request = t.conn.request.bind(t.conn);
    t.conn.request = ((method: string, params: unknown) =>
      method === "thread.answer_question"
        ? Promise.reject(new RpcFailure("unavailable", "not connected"))
        : request(method as "hello", params as never)) as typeof t.conn.request;
    t.press("1");
    fireEvent.click(t.card().getByRole("button", { name: "Send answer" }));
    await settle();
    t.card().getByText("That did not send. Try again.");
    expect(t.card().getByRole("radio", { name: /Above/ }).getAttribute("aria-checked")).toBe("true");
  });

  it("does_not_interrupt_a_message_being_written", async () => {
    const view = renderChat({ items: [makeItem("a", { type: "assistant_text", text: "Hi", streaming: false })] });
    await settle();
    const box = view.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement;
    box.focus();
    fireEvent.input(box, { target: { value: "And then" } });
    view.emit({ type: "upsert", item: asked([one("Where?", ["Above"])]) });
    await settle();
    expect(document.activeElement).toBe(box);
    within(view.getByRole("region", { name: "Claude is asking" })).getByRole("button", { name: "Open" });
  });

  it("a_number_typed_as_it_comes_up_is_no_answer", async () => {
    const view = renderChat({ items: [asked([one("Where?", ["Above"])])] });
    await settle();
    fireEvent.keyDown(document.body, { key: "1" });
    await wait(1000);
    expect(view.conn.calls.some((c) => c.method === "thread.answer_question")).toBe(false);
    fireEvent.keyDown(document.body, { key: "1" });
    await wait(300);
    expect(view.conn.calls.some((c) => c.method === "thread.answer_question")).toBe(true);
  });

  it("shows_the_recommended_mark_as_a_tag_and_answers_with_the_label_as_it_came", async () => {
    const t = await ask(one("Where?", ["Above (Recommended)"], "```\nab\n```"));
    t.card().getByText("Above");
    t.card().getByText("Recommended");
    t.card().getByText("ab");
    t.press("1");
    t.press("Enter");
    await settle();
    expect(t.sent()).toEqual([[["Above (Recommended)"]]]);
    within(t.container.querySelector<HTMLElement>('[data-item-id="q"]')!).getByText("Above");
  });
});
