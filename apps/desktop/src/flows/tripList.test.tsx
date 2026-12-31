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

async function show(places: TripPlace[]) {
  render(() => <TripList places={places} />);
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
    screen.getByText("Python library · 51 times in 29 chats · since 20 Dec");
    screen.getByText("Program on Laptop · 7 times in 1 chat · since 20 Dec");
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

  it("takes one off, and shows nothing at all without any", async () => {
    await show([{ id: "here", conn: fakeWith([pgrep]) }]);
    fireEvent.click(screen.getByRole("button", { name: "Take pgrep off the list" }));
    await vi.waitFor(() => expect(names()).toEqual([]));
    expect(screen.queryByText("Claude keeps failing on")).toBeNull();
  });
});
