import { createRoot, createSignal } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { RpcFailure } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import type { PairedPhone } from "../protocol/PairedPhone";
import type { PhoneStatus } from "../protocol/PhoneStatus";
import { createPhoneStore, type PhoneStore } from "./store";

const MINUTE = 60_000;
const phone = (id: string, extra: Partial<PairedPhone> = {}): PairedPhone => ({
  id,
  name: `Phone ${id}`,
  paired_ms: 1,
  link: "away",
  ...extra,
});

let dispose: () => void = () => {};

function start(status: Partial<PhoneStatus> = {}, here?: () => boolean) {
  const conn = createFakeConnection({ projects: [], sessions: [], threads: [], snapshots: {}, phone: status });
  let store!: PhoneStore;
  createRoot((end) => {
    dispose = end;
    store = createPhoneStore(conn, here);
  });
  const asked = (method: string) => conn.calls.filter((c) => c.method === method).length;
  return { conn, store, asked };
}

const settle = () => vi.advanceTimersByTimeAsync(0);

beforeEach(() => void vi.useFakeTimers({ now: 1_000_000 }));
afterEach(() => {
  dispose();
  vi.useRealTimers();
});

describe("phone store", () => {
  it("asks_nothing_of_the_core_until_the_page_is_open", async () => {
    const { conn } = start();
    await settle();
    expect(conn.calls).toEqual([]);
  });

  it("the_code_shows_only_while_the_page_is_open", async () => {
    const { conn, store, asked } = start();
    store.open();
    await settle();
    expect(store.code()).toBeDefined();
    expect(asked("phone.pair_start")).toBe(1);
    store.close();
    await settle();
    expect(asked("phone.pair_stop")).toBe(1);
    expect(store.code()).toBeUndefined();
    expect((await conn.request("phone.status", {})).code).toBeUndefined();
  });

  it("a_page_closed_before_its_code_came_still_stops_it", async () => {
    const { conn, store, asked } = start();
    const request = conn.request.bind(conn);
    let answer!: () => void;
    const wait = new Promise<void>((resolve) => (answer = resolve));
    conn.request = async (method, params) => {
      if (method === "phone.pair_start") await wait;
      return request(method, params);
    };
    store.open();
    await settle();
    store.close();
    answer();
    await settle();
    expect(asked("phone.pair_start")).toBe(1);
    expect(asked("phone.pair_stop")).toBeGreaterThan(0);
    expect((await conn.request("phone.status", {})).code).toBeUndefined();
    expect(store.code()).toBeUndefined();
  });

  it("with_a_phone_paired_a_code_comes_only_on_add_another", async () => {
    const { store, asked } = start({ phones: [phone("a")] });
    store.open();
    await settle();
    expect(asked("phone.pair_start")).toBe(0);
    expect(store.pairing()).toBe(false);
    store.addAnother();
    await settle();
    expect(store.pairing()).toBe(true);
    expect(store.code()).toBeDefined();
    store.cancelAdding();
    await settle();
    expect([store.pairing(), asked("phone.pair_stop")]).toEqual([false, 1]);
  });

  it("an_expired_code_is_followed_by_a_new_one_and_counts_down_till_then", async () => {
    const { store, asked } = start();
    store.open();
    await settle();
    const first = store.code()!.modules;
    expect(store.secondsLeft()).toBe(300);
    await vi.advanceTimersByTimeAsync(8_000);
    expect(store.secondsLeft()).toBe(292);
    await vi.advanceTimersByTimeAsync(5 * MINUTE - 8_000);
    expect(asked("phone.pair_start")).toBe(2);
    expect(store.code()!.modules).not.toBe(first);
    expect(store.secondsLeft()).toBe(300);
    store.close();
    await settle();
    await vi.advanceTimersByTimeAsync(10 * MINUTE);
    expect(asked("phone.pair_start")).toBe(2);
  });

  it("a_code_that_ends_with_the_owner_away_is_renewed_when_they_are_back", async () => {
    const [here, setHere] = createSignal(true);
    const { store, asked } = start({}, here);
    store.open();
    await settle();
    setHere(false);
    await vi.advanceTimersByTimeAsync(20 * MINUTE);
    expect([asked("phone.pair_start"), store.code()]).toEqual([1, undefined]);
    setHere(true);
    await settle();
    expect(asked("phone.pair_start")).toBe(2);
    expect(store.code()).toBeDefined();
  });

  it("a_phone_that_scans_the_code_is_joined_and_ends_it", async () => {
    const { conn, store, asked } = start({ phones: [phone("a")] });
    store.open();
    store.addAnother();
    await settle();
    conn.phoneScans("Second iPhone");
    await settle();
    expect(store.joined()?.name).toBe("Second iPhone");
    expect(store.pairing()).toBe(false);
    expect([asked("phone.pair_start"), asked("phone.pair_stop")]).toEqual([1, 0]);

    store.close();
    store.open();
    expect(store.joined()).toBeUndefined();
  });

  it("the_same_phone_paired_again_is_joined_too", async () => {
    const { conn, store } = start({ phones: [phone("a")] });
    store.open();
    await settle();
    store.addAnother();
    await settle();
    conn.emit("phone.changed", { phones: [phone("a", { paired_ms: 2 })] });
    await settle();
    expect(store.joined()?.id).toBe("a");
  });

  it("a_phone_coming_and_going_is_not_a_pairing", async () => {
    const { conn, store } = start({ phones: [phone("a")] });
    store.open();
    await settle();
    conn.emit("phone.changed", { phones: [phone("a", { link: "relay" })] });
    await settle();
    expect(store.joined()).toBeUndefined();
    expect(store.status()?.phones[0]?.link).toBe("relay");
  });

  it("removing_the_last_phone_brings_a_code_back", async () => {
    const { store } = start({ phones: [phone("a")] });
    store.open();
    await settle();
    await store.remove("a");
    await settle();
    expect(store.pairing()).toBe(true);
    expect(store.code()).toBeDefined();
  });

  it("a_code_that_cannot_be_made_says_why_and_waits_for_another_try", async () => {
    const { conn, store, asked } = start();
    const request = conn.request.bind(conn);
    let refuse = true;
    conn.request = async (method, params) => {
      if (method === "phone.pair_start" && refuse) {
        conn.calls.push({ method, params });
        throw new RpcFailure("unavailable", "The internet is not reachable.");
      }
      return request(method, params);
    };
    store.open();
    await settle();
    expect(store.codeProblem()).toBe("The internet is not reachable.");
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(asked("phone.pair_start")).toBe(1);
    refuse = false;
    store.retry();
    await settle();
    expect(store.codeProblem()).toBeUndefined();
    expect(store.code()).toBeDefined();
  });

  it("a_status_that_cannot_be_read_says_why_and_can_be_tried_again", async () => {
    const { conn, store } = start({ phones: [phone("a")] });
    const request = conn.request.bind(conn);
    let refuse = true;
    conn.request = async (method, params) => {
      if (refuse) throw new RpcFailure("internal", "The phones could not be read.");
      return request(method, params);
    };
    store.open();
    await settle();
    expect([store.problem(), store.status()]).toEqual(["The phones could not be read.", undefined]);
    refuse = false;
    store.retry();
    await settle();
    expect(store.problem()).toBeUndefined();
    expect(store.status()?.phones).toHaveLength(1);
  });

  it("a_core_that_went_away_is_asked_again_when_it_is_back", async () => {
    const { conn, store, asked } = start();
    store.open();
    await settle();
    conn.setState("closed");
    await settle();
    expect(store.away()).toBe(true);
    // The core that comes back has no code open.
    await conn.request("phone.pair_stop", {});
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(asked("phone.pair_start")).toBe(1);
    conn.setState("connecting");
    expect(store.away()).toBe(true);
    conn.setState("open");
    await settle();
    expect(store.away()).toBe(false);
    expect([asked("phone.status"), asked("phone.pair_start")]).toEqual([2, 2]);
    expect(store.code()).toBeDefined();
  });

  it("news_while_the_status_is_on_its_way_is_newer_than_it", async () => {
    const { conn, store } = start({ phones: [phone("a")] });
    const request = conn.request.bind(conn);
    let answer!: () => void;
    const wait = new Promise<void>((resolve) => (answer = resolve));
    conn.request = async (method, params) => {
      const old = await request(method, params);
      if (method === "phone.status") await wait;
      return old;
    };
    store.open();
    conn.emit("phone.changed", { phones: [phone("a", { link: "internet" })] });
    await settle();
    answer();
    await settle();
    expect(store.status()?.phones[0]?.link).toBe("internet");
  });
});
