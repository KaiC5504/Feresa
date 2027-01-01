import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { settle } from "../chat/testing";
import { RpcFailure } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import type { Trip } from "../protocol/Trip";
import { TripList, type TripPlace } from "./TripList";

const NOTHING = { projects: [], sessions: [], threads: [], snapshots: {} };
const since_ms = new Date(2026, 11, 20).getTime();
const pillow: Trip = { id: "1", kind: "python_library", name: "Pillow", times: 51, chats: 29, since_ms, install: "python -m pip install --no-input Pillow" };
const pgrep: Trip = { id: "2", kind: "not_bash", name: "pgrep", times: 9, chats: 6, since_ms };
const ui: Trip = { id: "3", kind: "path", name: "docs/ui", project: "Shop", times: 5, chats: 4, since_ms };
const jq: Trip = { id: "1", kind: "program", name: "jq", times: 7, chats: 1, since_ms, install: "winget install --id jqlang.jq" };

const fakeWith = (trips: Trip[]) => createFakeConnection({ ...NOTHING, trips });
const names = () => screen.queryAllByRole("listitem").map((row) => row.querySelector(".trip-name")?.textContent?.trim());

const opened = vi.fn();

async function show(places: TripPlace[]) {
  render(() => <TripList places={places} onOpen={opened} />);
  await settle();
}

beforeEach(() => vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"], shouldAdvanceTime: true, advanceTimeDelta: 20 }));
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("what Claude keeps failing on", () => {
  it("shows the three most frequent of all devices, each with where, how often and since when", async () => {
    await show([
      { id: "here", conn: fakeWith([pillow, pgrep, ui]) },
      { id: "l", name: "Laptop", conn: fakeWith([jq]) },
    ]);
    expect(names()).toEqual(["Pillow is not installed", "pgrep does not work in Bash", "jq is not installed"]);
    screen.getByText("51 times in 29 chats · since 20 Dec");
    screen.getByText("7 times in 1 chat · since 20 Dec");
    expect([...document.querySelectorAll(".trip-tag")].map((tag) => tag.textContent?.trim())).toEqual(["This PC", "This PC", "Laptop"]);
    expect(screen.getAllByRole("button", { name: /^Install/ })).toHaveLength(2);
  });

  it("installs on the entry's own device, and the next one takes its place", async () => {
    const [here, laptop] = [fakeWith([pillow, pgrep, ui]), fakeWith([jq])];
    const [asked, askedThere] = [vi.spyOn(here, "request"), vi.spyOn(laptop, "request")];
    await show([
      { id: "here", conn: here },
      { id: "l", name: "Laptop", conn: laptop },
    ]);
    fireEvent.click(screen.getByRole("button", { name: "Install jq" }));
    await settle();
    expect(askedThere).toHaveBeenCalledWith("trips.install", { trip_id: "1" });
    expect(asked).not.toHaveBeenCalledWith("trips.install", expect.anything());
    await vi.waitFor(() => expect(names()).toEqual(["Pillow is not installed", "pgrep does not work in Bash", "docs/ui is not there"]));
  });

  it("says why an install failed and keeps the entry", async () => {
    const conn = fakeWith([pillow]);
    const request = conn.request;
    conn.request = (async (method: never, params: never) => {
      if (method === "trips.install") throw new RpcFailure("bad_request", "Pillow was not installed. No network.");
      return request(method, params);
    }) as typeof request;
    await show([{ id: "here", conn }]);
    fireEvent.click(screen.getByRole("button", { name: "Install Pillow" }));
    await settle();
    expect(screen.getByRole("alert").textContent).toBe("Pillow was not installed. No network.");
    expect((screen.getByRole("button", { name: "Install Pillow" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("keeps the row that says why, whatever another device lists meanwhile", async () => {
    const [here, laptop] = [fakeWith([pillow, pgrep, { ...jq, id: "4" }, ui]), fakeWith([])];
    const request = here.request;
    let fail = (_: Error) => {};
    here.request = (async (method: never, params: never) => {
      if (method === "trips.install") await new Promise((_, no) => (fail = no));
      return request(method, params);
    }) as typeof request;
    const theirs = laptop.request;
    let listed: Trip[] = [];
    laptop.request = (async (method: never, params: never) => (method === "trips.list" ? listed : theirs(method, params))) as typeof theirs;
    await show([
      { id: "here", conn: here },
      { id: "l", name: "Laptop", conn: laptop },
    ]);
    fireEvent.click(screen.getByRole("button", { name: "Install jq" }));
    await settle();

    listed = [1, 2, 3].map((at) => ({ ...pgrep, id: `${at}`, name: `other${at}`, times: 100 + at }));
    await laptop.request("trips.set_by_itself", { on: false });
    await vi.waitFor(() => expect(names()).toEqual(["other3 does not work in Bash", "other2 does not work in Bash", "jq is not installed"]));
    fail(new RpcFailure("bad_request", "jq was not installed. No network."));
    await vi.waitFor(() => expect(screen.getByRole("alert").textContent).toBe("jq was not installed. No network."));
    await laptop.request("trips.set_by_itself", { on: false });
    await settle();
    expect(names()).toContain("jq is not installed");

    fireEvent.click(screen.getByRole("button", { name: "Take jq off the list" }));
    await vi.waitFor(() => expect(names()).toEqual(["other3 does not work in Bash", "other2 does not work in Bash", "other1 does not work in Bash"]));
  });

  it("says when chats find it only after a restart", async () => {
    const conn = fakeWith([jq]);
    const request = conn.request;
    conn.request = (async (method: never, params: never) => {
      const reply = await request(method, params);
      return method === "trips.install" ? { after_restart: true } : reply;
    }) as typeof request;
    await show([{ id: "l", name: "Laptop", conn }]);
    fireEvent.click(screen.getByRole("button", { name: "Install jq" }));
    await vi.waitFor(() => expect(names()).toEqual([]));
    screen.getByText("jq is installed. Chats find it once Laptop has restarted.");
  });

  it("names the project, the device and where else the file is", async () => {
    const places = (found_in: string[]): Trip => ({ ...ui, id: found_in.join(), found_in });
    await show([{ id: "l", name: "Laptop", conn: fakeWith([places(["apps/desktop"]), places([]), places(["", "old/docs"])]) }]);
    expect(screen.getAllByText("Shop")).toHaveLength(3);
    const numbers = "On Laptop · 5 times in 4 chats · since 20 Dec";
    screen.getByText(`It is in apps/desktop · ${numbers}`);
    screen.getByText(`Nowhere in the project · ${numbers}`);
    screen.getByText(`It is in the project's own folder and old/docs · ${numbers}`);
  });

  it("starts a session on the entry's device at one click, and opens it", async () => {
    const [here, laptop] = [fakeWith([pgrep]), fakeWith([{ ...ui, id: "9" }])];
    const [asked, askedThere] = [vi.spyOn(here, "request"), vi.spyOn(laptop, "request")];
    await show([
      { id: "here", conn: here },
      { id: "l", name: "Laptop", conn: laptop },
    ]);
    fireEvent.click(screen.getByRole("button", { name: "Let Claude fix docs/ui" }));
    await vi.waitFor(() => screen.getByText("Claude is fixing this"));
    expect(askedThere).toHaveBeenCalledWith("trips.fix", { trip_id: "9" });
    expect(asked).not.toHaveBeenCalledWith("trips.fix", expect.anything());
    expect(screen.queryByRole("button", { name: "Take docs/ui off the list" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Open the session that fixes docs/ui" }));
    expect(opened).toHaveBeenCalledWith("s-fix");
  });

  it("shows how each fix stands, and keeps a row for what was fixed", async () => {
    const as = (id: string, times: number, fix: Trip["fix"]): Trip => ({ ...ui, id, name: id, times, fix });
    const done = "The script has the right path";
    await show([
      {
        id: "here",
        conn: fakeWith([
          as("a", 9, { state: "needs_you", session_id: "s1" }),
          as("b", 8, { state: "did_not_hold", done }),
          as("c", 7, { state: "stopped", session_id: "s3" }),
          as("d", 0, { state: "fixed", done }),
        ]),
      },
    ]);
    expect(names()).toEqual(["a is not there", "c is not there", "d is not there"]);
    screen.getByText("Claude needs you");
    screen.getByText("Stopped before it was fixed");
    fireEvent.click(screen.getByRole("button", { name: "Take c off the list" }));
    await vi.waitFor(() => expect(names()).toEqual(["a is not there", "b is not there", "d is not there"]));
    screen.getByText("The fix did not hold · 8 times in 4 chats · since 20 Dec");
    screen.getByRole("button", { name: "Let Claude fix b" });
    screen.getByText(done);
    expect(screen.queryByRole("button", { name: "Open the session that fixes d" })).toBeNull();
  });

  it("offers no session on a device whose Feresa cannot start one", async () => {
    const conn = fakeWith([pgrep]);
    const request = conn.request;
    conn.request = (async (method: never, params: never) => {
      if (method === "trips.by_itself") throw new RpcFailure("bad_request", "Unknown method trips.by_itself.");
      return request(method, params);
    }) as typeof request;
    await show([{ id: "l", name: "Laptop", conn }]);
    expect(names()).toEqual(["pgrep does not work in Bash"]);
    expect(screen.queryByRole("button", { name: /^Let Claude fix/ })).toBeNull();
    expect(screen.queryByRole("switch")).toBeNull();
  });

  it("says that it is on while any device is, and turns them all off", async () => {
    const [here, laptop] = [fakeWith([pgrep]), fakeWith([])];
    await laptop.request("trips.set_by_itself", { on: true });
    await show([
      { id: "here", conn: here },
      { id: "l", name: "Laptop", conn: laptop },
    ]);
    const toggle = screen.getByRole("switch", { name: "Fix these by itself" });
    expect(toggle.getAttribute("aria-checked")).toBe("true");
    fireEvent.click(toggle);
    await vi.waitFor(() => expect(toggle.getAttribute("aria-checked")).toBe("false"));
    expect(await laptop.request("trips.by_itself", {})).toEqual({ on: false });
  });

  it("turns fixing by itself on for every device, and can be turned off with nothing on the list", async () => {
    const [here, laptop] = [fakeWith([]), fakeWith([jq])];
    await show([
      { id: "here", conn: here },
      { id: "l", name: "Laptop", conn: laptop },
    ]);
    const toggle = () => screen.getByRole("switch", { name: "Fix these by itself" });
    expect(toggle().getAttribute("aria-checked")).toBe("false");
    fireEvent.click(toggle());
    await vi.waitFor(() => expect(toggle().getAttribute("aria-checked")).toBe("true"));
    expect(await here.request("trips.by_itself", {})).toEqual({ on: true });
    expect(await laptop.request("trips.by_itself", {})).toEqual({ on: true });
    fireEvent.click(screen.getByRole("button", { name: "Take jq off the list" }));
    await vi.waitFor(() => screen.getByText("Nothing Claude keeps failing on"));
    fireEvent.click(toggle());
    await vi.waitFor(() => expect(screen.queryByRole("switch")).toBeNull());
  });

  it("reads the list again when a command after a merge begins or ends, not for each line it prints", async () => {
    const conn = fakeWith([pillow]);
    const asked = vi.spyOn(conn, "request");
    await show([{ id: "here", conn }]);
    const reads = async (last: string | undefined, done = false) => {
      asked.mockClear();
      const run = { command: "npm run stage", started_ms: 1, last, done };
      conn.emit("landing.changed", { session_id: "s", now: { session_id: "s", done: 0, total: 0, after: "runs", run } });
      await vi.advanceTimersByTimeAsync(300);
      return asked.mock.calls.filter(([method]) => method === "trips.list").length;
    };
    expect(await reads(undefined)).toBe(1);
    expect(await reads("Compiling")).toBe(0);
    expect(await reads("Staged", true)).toBe(1);
  });

  it("takes one off, and shows nothing at all without any", async () => {
    await show([{ id: "here", conn: fakeWith([pgrep]) }]);
    fireEvent.click(screen.getByRole("button", { name: "Take pgrep off the list" }));
    await vi.waitFor(() => expect(names()).toEqual([]));
    expect(screen.queryByText("Claude keeps failing on")).toBeNull();
  });
});
