import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { createSignal, Show } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import { LoadRings } from "./LoadRings";
import { ALONE_AFTER_MS, ALONE_EVERY_MS } from "./loadStore";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  localStorage.clear();
  vi.restoreAllMocks();
});

const { load } = fixtures;

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

function setup(first?: typeof load, workdir = "D:\\Repos\\Apps\\Feresa") {
  const conn = createFakeConnection({ projects: [], sessions: [], threads: [], snapshots: {}, load: first });
  const [shown, setShown] = createSignal(true);
  const view = render(() => (
    <ConnectionContext.Provider value={conn}>
      <Show when={shown()}>
        <LoadRings folder={{ path: workdir, of: "session" }} />
      </Show>
    </ConnectionContext.Provider>
  ));
  const readout = () => view.getByRole("group", { name: "PC load" });
  const part = (name: string) => within(readout()).getByText(name, { selector: ".load-name" }).closest<HTMLElement>(".load-part")!;
  const value = (name: string) => part(name).querySelector(".load-value")!.textContent;
  const asked = () => conn.calls.filter((c) => c.method === "load.watch").map((c) => (c.params as { on: boolean }).on);
  return { conn, view, readout, part, value, asked, setShown };
}

describe("PC load", () => {
  it("shows_cpu_and_ram_in_percent_and_the_space_left_on_the_sessions_drive", async () => {
    const { value } = setup(load);
    await settle();
    expect([value("CPU"), value("RAM"), value("Disk")]).toEqual(["14%", "41%", "535 GB"]);
  });

  it("shows_a_dash_until_the_first_reading_and_for_a_drive_that_is_not_there", async () => {
    const { conn, value } = setup(undefined, "\\\\server\\share\\Feresa");
    await settle();
    expect([value("CPU"), value("RAM"), value("Disk")]).toEqual(["–", "–", "–"]);
    conn.emit("load.changed", load);
    await settle();
    expect([value("CPU"), value("RAM"), value("Disk")]).toEqual(["14%", "41%", "–"]);
  });

  it("only_what_is_past_its_limit_turns_yellow", async () => {
    const { conn, part } = setup(load);
    const high = () => ["CPU", "RAM", "Disk"].filter((name) => part(name).classList.contains("load-high"));
    await settle();
    expect(high()).toEqual([]);
    conn.emit("load.changed", { ...load, cpu: 98, cpu_high: true });
    await settle();
    expect(high()).toEqual(["CPU"]);
    // Drive C is not the one this session is on.
    conn.emit("load.changed", { ...load, drives: load.drives.map((d) => ({ ...d, low: d.letter === "C" })) });
    await settle();
    expect(high()).toEqual([]);
    conn.emit("load.changed", { ...load, drives: load.drives.map((d) => ({ ...d, low: d.letter === "D" })) });
    await settle();
    expect(high()).toEqual(["Disk"]);
  });

  it("the_details_name_the_threads_the_sizes_and_the_drive_of_temporary_files", async () => {
    const { conn, view, readout } = setup(load);
    await settle();
    const rows = () => [...view.getByRole("tooltip", { hidden: true }).children].map((row) => [...row.children].map((c) => c.textContent));
    expect(rows()).toEqual([
      ["CPU", "14% of 24 threads"],
      ["RAM", "13.1 of 31.9 GB"],
      ["D: (this session)", "535 GB left of 787 GB"],
      ["C: (temporary files)", "277 GB left of 476 GB"],
    ]);
    // Out of sight they stay as they are, and seen they are of now.
    conn.emit("load.changed", { ...load, cpu: 60, temp_drive: "D" });
    await settle();
    expect(rows().map(([, value]) => value)).toContain("14% of 24 threads");
    fireEvent.pointerEnter(readout());
    expect(rows().map(([name]) => name)).toEqual(["CPU", "RAM", "D: (this session)"]);
    expect(rows()[0]![1]).toBe("60% of 24 threads");
    conn.emit("load.changed", { ...load, cpu: 61 });
    await settle();
    expect(rows()[0]![1]).toBe("61% of 24 threads");
    fireEvent.pointerLeave(readout());
    conn.emit("load.changed", { ...load, cpu: 62 });
    await settle();
    expect(rows()[0]![1]).toBe("61% of 24 threads");
    readout().focus();
    expect(rows()[0]![1]).toBe("62% of 24 threads");
  });

  describe("with_nobody_at_the_window", () => {
    async function alone() {
      vi.useFakeTimers();
      const it = setup(load);
      await vi.advanceTimersByTimeAsync(0);
      const read = async (cpu: number) => {
        it.conn.emit("load.changed", { ...load, cpu });
        await vi.advanceTimersByTimeAsync(2_000);
      };
      fireEvent.pointerMove(window, { screenX: 5, screenY: 5 });
      await vi.advanceTimersByTimeAsync(ALONE_AFTER_MS - 2_000);
      await read(20);
      expect(it.value("CPU")).toBe("20%");
      return { ...it, read };
    }

    it("shows_a_reading_every_10_s_and_always_the_last_one", async () => {
      const { read, value } = await alone();
      for (const cpu of [30, 31, 32]) {
        await read(cpu);
        expect(value("CPU")).toBe("20%");
      }
      await vi.advanceTimersByTimeAsync(ALONE_EVERY_MS);
      expect(value("CPU")).toBe("32%");
    });

    it.each([
      ["a key", () => fireEvent.keyDown(window, { key: "a" })],
      ["the wheel", () => fireEvent.wheel(window)],
      ["the pointer", () => fireEvent.pointerMove(window, { screenX: 6, screenY: 5 })],
      ["coming to the front", () => fireEvent.focus(window)],
    ])("shows_the_last_one_at_once_and_each_after_it_at_%s", async (_, touch) => {
      const { read, value } = await alone();
      await read(30);
      // Reported with the pointer lying still.
      fireEvent.pointerMove(window, { screenX: 5, screenY: 5 });
      expect(value("CPU")).toBe("20%");
      touch();
      expect(value("CPU")).toBe("30%");
      await read(40);
      expect(value("CPU")).toBe("40%");
    });
  });

  it("asks_for_readings_only_while_it_is_shown", async () => {
    const { asked, setShown } = setup(load);
    await settle();
    expect(asked()).toEqual([true]);
    setShown(false);
    await settle();
    expect(asked()).toEqual([true, false]);
  });

  it("asks_for_none_while_the_window_is_hidden", async () => {
    const { asked } = setup(load);
    await settle();
    const hidden = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
    document.dispatchEvent(new Event("visibilitychange"));
    await settle();
    expect(asked()).toEqual([true, false]);
    hidden.mockReturnValue("visible");
    document.dispatchEvent(new Event("visibilitychange"));
    await settle();
    expect(asked()).toEqual([true, false, true]);
  });

  it("asks_again_once_the_core_is_back", async () => {
    const { conn, asked } = setup(load);
    await settle();
    conn.setState("closed");
    conn.setState("open");
    await settle();
    expect(asked()).toEqual([true, true]);
  });
});
