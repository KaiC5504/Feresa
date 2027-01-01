import { cleanup, fireEvent, within } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, beforeAll, describe, expect, it, onTestFinished, vi } from "vitest";
import { RpcFailure } from "../client/connection";
import { CHAT_THREAD_ID } from "../dev/chatFixtures";
import type { AfterMerge } from "../protocol/AfterMerge";
import type { Decision } from "../protocol/Decision";
import type { IssueDraft } from "../protocol/IssueDraft";
import type { Item } from "../protocol/Item";
import type { SessionPlace } from "../protocol/SessionPlace";
import type { SkillProposal } from "../protocol/SkillProposal";
import type { Worked } from "../protocol/Worked";
import { makeItem, renderChat, settle, stubLayout } from "./testing";

beforeAll(stubLayout);
afterEach(cleanup);

const draft = (id: string, more: Partial<IssueDraft> = {}): IssueDraft => ({
  id,
  project_id: "feresa",
  thread_id: CHAT_THREAD_ID,
  title: `Title of ${id}`,
  body: "",
  labels: ["bug"],
  assignees: [],
  state: "draft",
  created_ms: 1,
  updated_ms: 1,
  ...more,
});

const skill: SkillProposal = {
  id: "s-1",
  revision: 1,
  thread_id: CHAT_THREAD_ID,
  name: "pdf-tables",
  source: "github.com/acme/skills",
  state: "open",
  files: [],
  fingerprint: "ab",
  signs: [],
  review: { type: "failed", message: "No verdict" },
};

const draftItem = (id: string, extra: Partial<Item> = {}) =>
  makeItem(`card-${id}`, { type: "issue_draft", draft_id: id, title: `Title of ${id}`, status: "done" }, extra);
const skillItem = makeItem("card-s-1", { type: "skill_card", skill_id: "s-1", name: "pdf-tables", status: "done" });
const asks = (id: string, state: Decision = "pending") =>
  makeItem(id, { type: "approval", kind: "command", title: `Run ${id}?`, can_allow_for_session: false, state });
const say = (id: string) => makeItem(id, { type: "assistant_text", text: `Said ${id}`, streaming: false });

async function show(items: Item[], drafts: IssueDraft[], skills: SkillProposal[] = [], more: Parameters<typeof renderChat>[0] = {}) {
  const view = renderChat({ items, issueDrafts: drafts, skills, ...more });
  await settle();
  await settle();
  const banner = () => view.container.querySelector<HTMLElement>(".waits-fold:not(.waits-gone) .waits");
  const line = () => banner()?.querySelector(".waits-top")?.textContent;
  const names = () => [...(banner()?.querySelectorAll(".waits-name") ?? [])].map((el) => el.textContent);
  return { ...view, banner, line, names };
}

describe("the banner of what waits in a chat", () => {
  it("counts the drafts not posted and the skills not decided on, and no other", async () => {
    const all = [draft("d1"), draft("d2", { state: "discarded" }), draft("d3")];
    const { line, names } = await show([draftItem("d1"), draftItem("d2"), say("a"), draftItem("d3"), skillItem], all, [skill]);
    expect(line()).toBe("2 drafted issues not posted · 1 skill to approve");
    expect(names()).toEqual(["Title of d1", "Title of d3", "pdf-tables"]);
  });

  it("counts a command suggested for after a merge until it is decided on", async () => {
    const command = "pwsh tools/stage.ps1";
    const suggestion: AfterMerge = {
      id: "a-1",
      revision: 1,
      thread_id: CHAT_THREAD_ID,
      project_id: "feresa",
      project: "Feresa",
      command,
      why: "It was renamed.",
      state: "open",
    };
    const card = makeItem("card-a-1", { type: "after_merge_card", suggestion_id: "a-1", command, status: "done" });
    const { conn, banner, container, line, names } = await show([card, say("a")], [], [], { afterMerges: [suggestion] });
    expect(line()).toBe("1 command to approve");
    expect(names()).toEqual([command]);
    fireEvent.click(within(banner()!).getByText("Review"));
    await settle();
    expect(container.querySelector<HTMLElement>(".chat-lit")!.dataset.itemId).toBe("card-a-1");
    await conn.request("after_merge.decide", { id: "a-1", approve: false });
    await settle();
    expect(banner()).toBeNull();
  });

  it("is not there with nothing left to decide", async () => {
    const { banner } = await show([draftItem("d1"), say("a")], [draft("d1", { state: "posted" })]);
    expect(banner()).toBeNull();
  });

  it("counts down as cards are dealt with anywhere, and goes with the last", async () => {
    const { conn, line, banner } = await show([draftItem("d1"), draftItem("d2"), skillItem], [draft("d1"), draft("d2")], [skill]);
    await conn.request("draft.discard", { draft_id: "d1" });
    await settle();
    expect(line()).toBe("1 drafted issue not posted · 1 skill to approve");
    fireEvent.click(within(banner()!).getByText("Post"));
    await settle();
    expect(line()).toBe("1 skill to approve");
    await conn.request("skill.reject", { skill_id: "s-1" });
    await settle();
    expect(banner()).toBeNull();
  });

  it("shows a card that comes in while the chat is open", async () => {
    const { conn, emit, banner, line } = await show([say("a")], []);
    expect(banner()).toBeNull();
    const made = await conn.request("draft.create", { thread_id: CHAT_THREAD_ID, title: "New", body: "", labels: [], assignees: [] });
    emit({ type: "upsert", item: draftItem(made.id) });
    await settle();
    await settle();
    expect(line()).toBe("1 drafted issue not posted");
  });

  it("names a card from before the loaded messages, and goes to it", async () => {
    const items = [draftItem("d1"), ...Array.from({ length: 900 }, (_, i) => say(`t${i}`)), draftItem("d2")];
    const { container, conn, banner, line, store } = await show(items, [draft("d1"), draft("d2")]);
    expect(store().ids()).not.toContain("card-d1");
    expect(line()).toBe("2 drafted issues not posted");
    fireEvent.click(within(banner()!).getByText("Title of d1"));
    await expect.poll(() => container.querySelector('[data-item-id="card-d1"]')?.className).toContain("chat-lit");
    expect(line()).toBe("2 drafted issues not posted");
    expect(conn.calls.some((call) => call.method === "thread.cards")).toBe(true);
  });

  it("counts a draft made by an agent of the chat, and goes to it in the agent's tab", async () => {
    const [shown, setShown] = createSignal<string>();
    const opened: string[][] = [];
    const agent = makeItem("agent", { type: "subagent", label: "Explore", prompt: "Look", status: "done" });
    const steps = Array.from({ length: 400 }, (_, i) => ({ ...say(`t${i}`), parent_id: "agent" }));
    const view = await show([agent, ...steps, draftItem("d1", { parent_id: "agent" })], [draft("d1")], [], {
      agent: shown,
      onOpenAgent: (...what) => {
        opened.push(what);
        setShown(what[1]);
      },
    });
    expect(view.line()).toBe("1 drafted issue not posted");
    fireEvent.click(within(view.banner()!).getByText("Title of d1"));
    const card = () => view.container.querySelector('.agent-view [data-item-id="card-d1"]');
    await expect.poll(() => card()?.className).toContain("chat-lit");
    expect(opened).toEqual([[CHAT_THREAD_ID, "agent", "Explore"]]);
  });

  it("counts a skill proposed twice once, at its newer card", async () => {
    const again = { ...skillItem, id: "card-again" };
    const { container, banner, line } = await show([skillItem, say("a"), again], [], [skill]);
    expect(line()).toBe("1 skill to approve");
    fireEvent.click(within(banner()!).getByText("Review"));
    await settle();
    expect([...container.querySelectorAll<HTMLElement>(".chat-lit")].map((el) => el.dataset.itemId)).toEqual(["card-again"]);
  });

  it("names a step that waits for the owner's OK once the chat has gone on under it, until it is answered", async () => {
    const { container, emit, banner, line } = await show([say("a"), asks("deploy"), asks("clean")], []);
    expect(banner()).toBeNull();
    emit({ type: "upsert", item: say("b") });
    await settle();
    expect(line()).toBe("2 steps wait for your OK");
    fireEvent.click(within(banner()!).getByText("Run deploy?"));
    await expect.poll(() => container.querySelector('[data-item-id="deploy"]')?.className).toContain("chat-lit");
    emit({ type: "upsert", item: asks("deploy", "allowed") });
    await settle();
    expect(line()).toBe("1 step waits for your OK");
    emit({ type: "upsert", item: asks("clean", "expired") });
    await settle();
    expect(banner()).toBeNull();
  });

  it("leaves out a step still in sight above one that is answered", async () => {
    const { emit, banner } = await show([asks("deploy"), asks("clean")], []);
    emit({ type: "upsert", item: asks("clean", "denied") });
    await settle();
    expect(banner()).toBeNull();
  });

  it("names a step at the end of the chat while the owner is scrolled up from it, but not as they scroll past", async () => {
    const before = Array.from({ length: 30 }, (_, i) => say(`t${i}`));
    const { container, emit, banner, line } = await show([...before, asks("deploy")], []);
    const scroller = container.querySelector<HTMLElement>(".chat-scroll")!;
    const end = scroller.scrollHeight - scroller.clientHeight;
    const scroll = (top: number) => {
      scroller.scrollTop = top;
      fireEvent.scroll(scroller);
    };
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    onTestFinished(() => void vi.useRealTimers());

    scroll(end - 600);
    vi.advanceTimersByTime(300);
    scroll(end);
    vi.advanceTimersByTime(1000);
    expect(banner()).toBeNull();

    scroll(end - 600);
    vi.advanceTimersByTime(1000);
    expect(line()).toBe("1 step waits for your OK");
    emit({ type: "upsert", item: asks("clean") });
    await settle();
    vi.advanceTimersByTime(1000);
    expect(line()).toBe("2 steps wait for your OK");

    scroll(scroller.scrollHeight - scroller.clientHeight);
    vi.advanceTimersByTime(300);
    expect(line()).toBe("2 steps wait for your OK");
    vi.advanceTimersByTime(1000);
    expect(banner()).toBeNull();
  });

  it("does not count the chat as working while only a background agent's step waits", async () => {
    const sent = (worked: Worked) =>
      makeItem("sent", { type: "user_message", text: "Go", images: [], mentions: [], attachments: [], queued: false, held_back: false, worked });
    const { container, emit } = await show([sent({ ms: 0, since_ms: 1 }), say("a"), asks("deploy")], [], [], { status: "needs_approval" });
    const has = (label: string) => container.querySelector(`[aria-label="${label}"]`) !== null;
    expect([has("Stop"), has("Send")]).toEqual([true, false]);
    emit({ type: "upsert", item: sent({ ms: 5000, outcome: "completed" }) });
    await settle();
    expect([has("Stop"), has("Send")]).toEqual([false, true]);
    expect(container.querySelector(".turn-line")?.textContent).toBe("Worked for 5s");
    expect(container.querySelector('[data-item-id="deploy"]')?.textContent).toContain("Allow once");
  });

  it("names a step that waits from before the loaded messages, until it is answered elsewhere", async () => {
    const { emit, line, banner } = await show([asks("deploy"), ...Array.from({ length: 900 }, (_, i) => say(`t${i}`))], []);
    expect(line()).toBe("1 step waits for your OK");
    emit({ type: "upsert", item: asks("deploy", "allowed") });
    await settle();
    expect(banner()).toBeNull();
  });

  it("names a step that waits while an agent's tab covers the chat, and goes back to the chat for it", async () => {
    const [shown, setShown] = createSignal<string | undefined>("agent");
    const agent = makeItem("agent", { type: "subagent", label: "Explore", prompt: "Look", status: "running" });
    const { container, line, banner } = await show([agent, asks("deploy")], [], [], {
      agent: shown,
      onOpenChat: () => setShown(undefined),
    });
    expect(line()).toBe("1 step waits for your OK");
    fireEvent.click(within(banner()!).getByText("Review"));
    await expect.poll(() => container.querySelector('[data-item-id="deploy"]')?.className).toContain("chat-lit");
    expect(shown()).toBeUndefined();
    expect(banner()).toBeNull();
  });

  it("leaves out a card that is rewound away", async () => {
    const { emit, banner } = await show([say("a"), draftItem("d1")], [draft("d1")]);
    expect(banner()).not.toBeNull();
    emit({ type: "removed", item_id: "card-d1" });
    await settle();
    expect(banner()).toBeNull();
  });

  it("is right again after the connection was lost", async () => {
    const { conn, line, banner } = await show([draftItem("d1"), draftItem("d2")], [draft("d1"), draft("d2")]);
    conn.setState("closed");
    conn.setState("open");
    await settle();
    await settle();
    expect(line()).toBe("2 drafted issues not posted");
    await conn.request("draft.discard", { draft_id: "d1" });
    await conn.request("draft.discard", { draft_id: "d2" });
    await settle();
    expect(banner()).toBeNull();
  });

  it("is not there while the session is on another device", async () => {
    const placeOf = (): SessionPlace => ({ type: "moved", device_id: "l", device: "Laptop" });
    const { banner, container } = await show([draftItem("d1")], [draft("d1")], [], { moves: { placeOf } });
    expect(container.querySelector('[data-item-id="card-d1"]')).not.toBeNull();
    expect(banner()).toBeNull();
  });

  it("keeps a draft whose post failed, and says why", async () => {
    const { conn, banner, line } = await show([draftItem("d1")], [draft("d1")]);
    const request = conn.request;
    conn.request = ((method: string, params: never) =>
      method === "draft.post"
        ? Promise.reject(new RpcFailure("unavailable", "GitHub did not answer."))
        : request(method as never, params)) as typeof conn.request;
    fireEvent.click(within(banner()!).getByText("Post"));
    await settle();
    within(banner()!).getByText("GitHub did not answer.");
    expect(line()).toBe("1 drafted issue not posted");
  });

  it("does not post a draft that is being edited on its card", async () => {
    const { container, banner } = await show([draftItem("d1")], [draft("d1")]);
    const post = () => within(banner()!).getByText("Post") as HTMLButtonElement;
    const card = within(container.querySelector<HTMLElement>('[data-item-id="card-d1"]')!);
    expect(post().disabled).toBe(false);
    fireEvent.click(card.getByLabelText("Show draft"));
    fireEvent.click(card.getByText("Edit"));
    expect(post().disabled).toBe(true);
    fireEvent.click(card.getByText("Cancel"));
    expect(post().disabled).toBe(false);
  });
});
