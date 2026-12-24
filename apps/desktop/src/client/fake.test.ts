import { afterEach, describe, expect, it, vi } from "vitest";
import { fixtures } from "../dev/fixtures";
import type { Events } from "../protocol/methods";
import { createFakeConnection } from "./fake";

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

describe("fake connection", () => {
  it("records a copy of the params, not the caller's object", async () => {
    const conn = createFakeConnection(fixtures);
    const params = { session_id: "toast", title: "Before" };
    await conn.request("session.update", params);
    params.title = "After";
    expect(conn.calls).toEqual([{ method: "session.update", params: { session_id: "toast", title: "Before" } }]);
  });

  it("makes one session for several issues on an issues branch", async () => {
    const conn = createFakeConnection(fixtures);
    const issue = (number: number) => ({
      kind: "issue" as const,
      number,
      title: `Issue ${number}`,
      url: `https://github.com/KaiC5504/Feresa/issues/${number}`,
    });
    const session = await conn.request("session.create", {
      project_id: "feresa",
      worktree: true,
      from: issue(4),
      more_issues: [issue(2), issue(3)],
    });
    expect(session.worktree?.branch).toBe("issues-2-3-4");
    expect(session.issue).toEqual(issue(4));
    expect(session.more_issues).toEqual([issue(2), issue(3)]);
  });

  it("delivers events on a microtask, each handler on its own", async () => {
    const conn = createFakeConnection(fixtures);
    const seen: string[] = [];
    conn.on("session.removed", () => {
      throw new Error("a broken handler");
    });
    conn.on("session.removed", ({ session_id }) => seen.push(session_id));
    const errors = vi.fn();
    process.on("uncaughtException", errors);
    try {
      conn.emit("session.removed", { session_id: "toast" });
      expect(seen).toEqual([]);
      await settle();
    } finally {
      process.off("uncaughtException", errors);
    }
    expect(seen).toEqual(["toast"]);
  });

  it("counts the same handler registered twice as two", async () => {
    const conn = createFakeConnection(fixtures);
    const handler = vi.fn();
    const off = conn.on("project.removed", handler);
    conn.on("project.removed", handler);
    conn.emit("project.removed", { project_id: "lockbox" });
    await settle();
    expect(handler).toHaveBeenCalledTimes(2);
    off();
    conn.emit("project.removed", { project_id: "lockbox" });
    await settle();
    expect(handler).toHaveBeenCalledTimes(3);
  });

  it("broadcasts every change, to the connection that asked too", async () => {
    const conn = createFakeConnection(fixtures);
    const heard: string[] = [];
    for (const event of [
      "project.changed",
      "project.removed",
      "session.changed",
      "session.removed",
      "thread.changed",
    ] as const satisfies (keyof Events)[]) {
      conn.on(event, () => heard.push(event));
    }
    const project = await conn.request("project.add", { path: "D:\\Repos\\Apps\\Sona" });
    const session = await conn.request("session.create", { project_id: project.id });
    await conn.request("session.update", { session_id: session.id, pinned: true });
    const thread = await conn.request("thread.create", { session_id: session.id, agent: "claude" });
    await conn.request("thread.rename", { thread_id: thread.id, title: "Renamed" });
    await conn.request("session.delete", { session_id: "toast" });
    await conn.request("project.remove", { project_id: project.id });
    await settle();
    // Removals carry no events for what went with them.
    expect(heard).toEqual([
      "project.changed",
      "session.changed",
      "session.changed",
      "thread.changed",
      "session.changed",
      "thread.changed",
      "session.removed",
      "project.removed",
    ]);
  });

  it("a session and its first chat are renamed together, a later chat alone", async () => {
    const conn = createFakeConnection(fixtures);
    const names = async () => [
      (await conn.request("session.list", {})).find((s) => s.id === "toast")?.title,
      ...(await conn.request("thread.list", { session_id: "toast" })).map((t) => t.title),
    ];
    const later = await conn.request("thread.create", { session_id: "toast", agent: "claude" });
    await conn.request("session.update", { session_id: "toast", title: "From the sidebar" });
    expect(await names()).toEqual(["From the sidebar", "From the sidebar", later.title]);
    await conn.request("thread.rename", { thread_id: "toast-claude", title: "From the tab" });
    expect(await names()).toEqual(["From the tab", "From the tab", later.title]);
    await conn.request("thread.rename", { thread_id: later.id, title: "Later" });
    expect(await names()).toEqual(["From the tab", "From the tab", "Later"]);
  });

  it("closing a thread only stops its events; the chat stays", async () => {
    const conn = createFakeConnection(fixtures);
    await conn.request("thread.open", { thread_id: "toast-claude" });
    expect(conn.subscribed.has("toast-claude")).toBe(true);
    await conn.request("thread.close", { thread_id: "toast-claude" });
    expect(conn.subscribed.has("toast-claude")).toBe(false);
    expect((await conn.request("thread.list", { session_id: "toast" })).map((t) => t.id)).toEqual(["toast-claude"]);
    await expect(conn.request("thread.open", { thread_id: "toast-claude" })).resolves.toMatchObject({
      thread: { id: "toast-claude" },
    });
  });

  it("posts a draft as a new issue and tells every listener", async () => {
    const conn = createFakeConnection(fixtures);
    const changed: Events["draft.changed"][] = [];
    conn.on("draft.changed", (draft) => changed.push(draft));
    const draft = await conn.request("draft.create", {
      thread_id: "toast-claude",
      title: "Menu tick",
      body: "It sits high.",
      labels: ["bug"],
      assignees: [],
    });
    const posted = await conn.request("draft.post", { draft_id: draft.id });
    expect(posted).toMatchObject({ state: "posted", posted: { kind: "issue", title: "Menu tick" } });
    await expect(conn.request("draft.list", { project_id: draft.project_id })).resolves.toEqual([]);
    await expect(conn.request("draft.post", { draft_id: draft.id })).rejects.toMatchObject({ code: "conflict" });
    const issues = await conn.request("github.list", {
      project_id: draft.project_id,
      kind: "issue",
      closed: false,
      query: "tick",
    });
    expect(issues.items.map((s) => s.title)).toEqual(["Menu tick"]);
    await settle();
    expect(changed.map((d) => d.state)).toEqual(["draft", "posted"]);
  });

  it("suggests bookmarks before the most visited pages and forgets all but them", async () => {
    const conn = createFakeConnection({
      ...fixtures,
      browser: {
        history: [
          { url: "https://once.test/", title: "Docs", visited_ms: 2 },
          { url: "https://docs.test/", title: "Often", visited_ms: 1, visits: 4 },
        ],
        bookmarks: [{ url: "https://starred.test/", title: "My docs", created_ms: 1 }],
      },
    });
    const urls = (pages: { url: string }[]) => pages.map((p) => p.url);
    const found = await conn.request("browser.suggest", { query: "DOCS", limit: 8 });
    expect(urls(found)).toEqual(["https://starred.test/", "https://docs.test/", "https://once.test/"]);
    await conn.request("browser.visit", { url: "https://starred.test/", title: "Release notes" });
    await expect(conn.request("browser.suggest", { query: "release", limit: 8 })).resolves.toEqual([
      { url: "https://starred.test/", title: "My docs", bookmarked: true },
    ]);
    await conn.request("browser.forget", { url: "https://starred.test/" });
    await conn.request("browser.visit", { url: "https://docs.test/", title: "Often" });
    await conn.request("browser.visit", { url: "about:blank", title: "" });
    const history = await conn.request("browser.history", { limit: 8 });
    expect(urls(history)).toEqual(["https://docs.test/", "https://once.test/"]);
    await conn.request("browser.forget", {});
    await expect(conn.request("browser.history", { limit: 8 })).resolves.toEqual([]);
    expect(urls(await conn.request("browser.bookmarks", {}))).toEqual(["https://starred.test/"]);
  });

  it("lists GitHub 30 at a time", async () => {
    const summary = (number: number) => ({
      kind: "issue" as const,
      number,
      title: `Issue ${number}`,
      state: "open" as const,
      draft: false,
      author: "octocat",
      created_ms: 0,
      updated_ms: 0,
      comments: 0,
      labels: [],
      url: `https://github.com/o/r/issues/${number}`,
    });
    const conn = createFakeConnection({
      ...fixtures,
      github: { pages: { issue: Array.from({ length: 31 }, (_, i) => summary(31 - i)) } },
    });
    const params = { project_id: "p", kind: "issue" as const, closed: false, query: "" };
    const first = await conn.request("github.list", params);
    expect([first.items.length, first.total, first.cursor]).toEqual([30, 31, "30"]);
    const second = await conn.request("github.list", { ...params, cursor: first.cursor });
    expect([second.items.map((s) => s.number), second.cursor]).toEqual([[1], undefined]);
  });

  describe("devices and moves", () => {
    afterEach(() => vi.useRealTimers());

    const open = async () => {
      vi.useFakeTimers();
      const conn = createFakeConnection(fixtures);
      const { devices } = await conn.request("device.list", {});
      const [laptop, mini] = devices;
      if (laptop === undefined || mini === undefined) throw new Error("two devices are paired");
      return { conn, devices, laptop, mini };
    };
    const placeOf = async (conn: ReturnType<typeof createFakeConnection>, id: string) =>
      (await conn.request("session.list", {})).find((s) => s.id === id)?.place;

    it("has a laptop that is on and a Mac mini that is off", async () => {
      const { devices } = await open();
      expect(devices.map((d) => [d.name, d.online])).toEqual([
        ["Laptop", true],
        ["Mac mini", false],
      ]);
    });

    it("moves a session through every phase, and it can be taken back", async () => {
      const { conn, laptop } = await open();
      const phases: string[] = [];
      const places: (string | undefined)[] = [];
      conn.on("move.changed", (move) => phases.push(move.phase.type));
      conn.on("session.changed", (session) => places.push(session.place?.type));
      const started = await conn.request("session.move", { session_id: "toast", device_id: laptop.id });
      expect(started).toMatchObject({ device: "Laptop", phase: { type: "waiting" } });
      await expect(
        conn.request("session.move", { session_id: "toast", device_id: laptop.id }),
      ).rejects.toMatchObject({ code: "conflict" });
      await expect(conn.request("device.unpair", { device_id: laptop.id })).rejects.toMatchObject({ code: "conflict" });
      await vi.runAllTimersAsync();
      expect([...new Set(phases)]).toEqual(["waiting", "closing", "sending", "starting", "handing_over", "done"]);
      expect(places).toEqual(["moving", "moved"]);
      expect(await placeOf(conn, "toast")).toEqual({ type: "moved", device_id: laptop.id, device: "Laptop" });
      expect(await conn.request("move.list", {})).toMatchObject([{ id: started.id, phase: { type: "done" } }]);

      const taken = await conn.request("session.take", { session_id: "toast" });
      expect(taken.place).toBeUndefined();
      await expect(conn.request("session.take", { session_id: "toast" })).rejects.toMatchObject({ code: "conflict" });
    });

    it("says when a move came to its phase", async () => {
      const { conn, laptop } = await open();
      const started = await conn.request("session.move", { session_id: "toast", device_id: laptop.id });
      expect(started.updated_ms).toBe(Date.now());
      await vi.runAllTimersAsync();
      expect((await conn.request("move.list", {}))[0]?.updated_ms).toBe(Date.now());
    });

    it("says moved once it hands over, and takes the session back from there", async () => {
      const { conn, laptop } = await open();
      const seen: string[] = [];
      const place = async () => (await conn.request("session.list", {})).find((s) => s.id === "toast")?.place?.type ?? "here";
      conn.on("move.changed", (move) => void place().then((at) => seen.push(`${move.phase.type} ${at}`)));
      await conn.request("session.move", { session_id: "toast", device_id: laptop.id });
      while (!seen.some((s) => s.startsWith("handing_over"))) await vi.advanceTimersByTimeAsync(50);
      expect(seen.at(-1)).toBe("handing_over moved");
      expect((await conn.request("session.take", { session_id: "toast" })).place).toBeUndefined();
      await vi.runAllTimersAsync();
      expect(await conn.request("move.list", {})).toMatchObject([{ phase: { type: "cancelled" } }]);
      expect(await place()).toBe("here");
    });

    it("takes a session still on its way here", async () => {
      const conn = createFakeConnection({
        ...fixtures,
        moves: [
          {
            id: "m1",
            session_id: "from-pc",
            device_id: "9b3e",
            device: "PC",
            phase: { type: "handing_over" },
            updated_ms: 0,
            left_out: [],
            arriving: { title: "Fix the login", project: "Sona" },
          },
        ],
      });
      const taken = await conn.request("session.take", { session_id: "from-pc" });
      expect(taken).toMatchObject({ id: "from-pc", title: "Fix the login" });
      expect(taken.place).toBeUndefined();
      expect((await conn.request("project.list", {})).find((p) => p.id === taken.project_id)?.name).toBe("Sona");
      expect(await conn.request("move.list", {})).toMatchObject([{ id: "m1", phase: { type: "done" } }]);
    });

    it("cancels a move only while it waits", async () => {
      const { conn, laptop } = await open();
      const phases: string[] = [];
      conn.on("move.changed", (move) => phases.push(move.phase.type));
      await conn.request("session.move", { session_id: "toast", device_id: laptop.id });
      await conn.request("session.move_cancel", { session_id: "toast" });
      await vi.runAllTimersAsync();
      expect(phases).toEqual(["waiting", "cancelled"]);
      expect(await placeOf(conn, "toast")).toBeUndefined();

      await conn.request("session.move", { session_id: "toast", device_id: laptop.id });
      await vi.advanceTimersToNextTimerAsync();
      await expect(conn.request("session.move_cancel", { session_id: "toast" })).rejects.toMatchObject({
        code: "conflict",
      });
    });

    it("does not move while the check has something to answer", async () => {
      const { conn, laptop, mini } = await open();
      const off = await conn.request("session.move_check", { session_id: "toast", device_id: mini.id });
      expect(off.problem).toBe("Mac mini is off.");
      await expect(conn.request("session.move", { session_id: "toast", device_id: mini.id })).rejects.toMatchObject({
        code: "bad_request",
      });

      const busy = createFakeConnection({
        ...fixtures,
        moveChecks: {
          toast: {
            running: [{ kind: "chat", name: "Review", can_wait: true, can_stop: true }],
            missing_project: { bytes: 1000, folder: "D:\\Repos\\Apps\\Feresa" },
            shares_folder: [],
          },
        },
      });
      const params = { session_id: "toast", device_id: laptop.id };
      const refused = { code: "bad_request" };
      await expect(busy.request("session.move", params)).rejects.toMatchObject(refused);
      await expect(busy.request("session.move", { ...params, running: "stop" })).rejects.toMatchObject(refused);
      const answered = { ...params, running: "stop" as const, project_folder: "D:\\Repos\\Apps\\Feresa" };
      await expect(busy.request("session.move", answered)).resolves.toMatchObject({ device: "Laptop" });
    });

    it("waits only for what can end by itself", async () => {
      const conn = createFakeConnection({
        ...fixtures,
        moveChecks: {
          toast: {
            running: [{ kind: "question", name: "Which one?", can_wait: false, can_stop: true }],
            shares_folder: [],
          },
          resume: {
            running: [{ kind: "other_session", name: "Menu tick", can_wait: true, can_stop: false }],
            shares_folder: ["Menu tick"],
          },
        },
      });
      const laptop = (await conn.request("device.list", {})).devices[0];
      if (laptop === undefined) throw new Error("a laptop is paired");
      const move = (session_id: string, running: "wait" | "stop") =>
        conn.request("session.move", { session_id, device_id: laptop.id, running });
      vi.useFakeTimers();
      await expect(move("toast", "wait")).rejects.toMatchObject({ code: "bad_request" });
      await expect(move("toast", "stop")).resolves.toMatchObject({ phase: { type: "waiting" } });
      await expect(move("resume", "wait")).resolves.toMatchObject({ phase: { type: "waiting" } });
    });

    it("stops what it can and waits for the rest when told to stop", async () => {
      const conn = createFakeConnection({
        ...fixtures,
        moveChecks: {
          toast: {
            running: [
              { kind: "question", name: "Which one?", can_wait: false, can_stop: true },
              { kind: "other_session", name: "Menu tick", can_wait: true, can_stop: false },
            ],
            shares_folder: ["Menu tick"],
          },
        },
      });
      const laptop = (await conn.request("device.list", {})).devices[0]!;
      vi.useFakeTimers();
      const move = (running: "wait" | "stop") =>
        conn.request("session.move", { session_id: "toast", device_id: laptop.id, running });
      await expect(move("wait")).rejects.toMatchObject({ code: "bad_request" });
      await expect(move("stop")).resolves.toMatchObject({ phase: { type: "waiting" } });
    });

    it("cancels a waiting move when the owner writes in the session", async () => {
      const { conn, laptop } = await open();
      await conn.request("session.move", { session_id: "toast", device_id: laptop.id });
      await conn.request("thread.send", { thread_id: "toast-claude", text: "Wait", images: [], mentions: [] });
      await vi.runAllTimersAsync();
      expect(await conn.request("move.list", {})).toMatchObject([{ phase: { type: "cancelled" } }]);
    });

    it("lists a session's drafts only on the device it is on", async () => {
      const { conn, laptop } = await open();
      const draft = await conn.request("draft.create", {
        thread_id: "toast-claude",
        title: "Toast twice",
        body: "",
        labels: [],
        assignees: [],
      });
      const listed = async () => (await conn.request("draft.list", { project_id: "feresa" })).map((d) => d.id);
      expect(await listed()).toEqual([draft.id]);
      await conn.request("session.move", { session_id: "toast", device_id: laptop.id });
      await vi.runAllTimersAsync();
      expect(await listed()).toEqual([]);
      await expect(conn.request("draft.post", { draft_id: draft.id })).rejects.toMatchObject({ code: "conflict" });
      await conn.request("session.take", { session_id: "toast" });
      expect(await listed()).toEqual([draft.id]);
    });

    it("pairs a found device once both sides say the digits match", async () => {
      const { conn } = await open();
      const { pairing } = await conn.request("device.pair_start", {});
      const found = pairing?.found[0];
      if (found === undefined) throw new Error("a device is found");
      await conn.request("device.pair_pick", { device_id: found.id });
      const asked = (await conn.request("device.list", {})).pairing?.confirm;
      expect(asked).toMatchObject({ device: found, confirmed_here: false });
      expect(asked?.digits).toMatch(/^\d{6}$/);
      await conn.request("device.pair_confirm", { same: true });
      expect((await conn.request("device.list", {})).pairing?.confirm?.confirmed_here).toBe(true);
      await vi.runAllTimersAsync();
      const after = await conn.request("device.list", {});
      expect(after.pairing).toBeUndefined();
      expect(after.devices.map((d) => d.name)).toContain(found.name);
    });

    it("pairs nothing after a no", async () => {
      const { conn, devices } = await open();
      await conn.request("device.pair_start", {});
      await conn.request("device.pair_address", { address: "192.168.1.30:51820" });
      await conn.request("device.pair_confirm", { same: false });
      await vi.runAllTimersAsync();
      const after = await conn.request("device.list", {});
      expect(after.pairing?.confirm).toBeUndefined();
      expect(after.pairing?.failed).toBeDefined();
      expect(after.devices).toEqual(devices);
    });

    it("takes one try per press of Pair a device", async () => {
      const { conn } = await open();
      const { pairing } = await conn.request("device.pair_start", {});
      const found = pairing?.found[0];
      if (found === undefined) throw new Error("a device is found");
      await conn.request("device.pair_pick", { device_id: found.id });
      await conn.request("device.pair_confirm", { same: false });
      const conflict = { code: "conflict" };
      await expect(conn.request("device.pair_pick", { device_id: found.id })).rejects.toMatchObject(conflict);
      await expect(conn.request("device.pair_address", { address: "192.168.1.30:51820" })).rejects.toMatchObject(conflict);
      await conn.request("device.pair_start", {});
      await expect(conn.request("device.pair_pick", { device_id: found.id })).resolves.toEqual({});
    });

    it("renames this device or a paired one, and unpairs", async () => {
      const { conn, laptop, mini } = await open();
      await conn.request("device.rename", { name: "Desk" });
      await conn.request("device.rename", { device_id: laptop.id, name: "Travel" });
      await conn.request("device.unpair", { device_id: mini.id });
      const after = await conn.request("device.list", {});
      expect([after.name, ...after.devices.map((d) => d.name)]).toEqual(["Desk", "Travel"]);
    });
  });
});
