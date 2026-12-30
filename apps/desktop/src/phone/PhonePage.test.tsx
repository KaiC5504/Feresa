import { cleanup, fireEvent, render, waitFor, within } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { ConnectionContext, RpcFailure } from "../client/connection";
import { createFakeConnection, type FakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import { githubFixtures } from "../dev/githubFixtures";
import { pickRequest } from "../picker/request";
import type { NotifyTrouble } from "../protocol/NotifyTrouble";
import type { PairedPhone } from "../protocol/PairedPhone";
import type { PhoneStatus } from "../protocol/PhoneStatus";

// The chat has its own tests; here it only has to show that a chat is open.
vi.mock("../chat/ChatView", () => ({
  ChatView(props: { threadId: string }) {
    const el = document.createElement("section");
    el.setAttribute("aria-label", "Chat");
    el.textContent = props.threadId;
    return el;
  },
}));

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
const callsOf = (conn: FakeConnection, method: string) => conn.calls.filter((c) => c.method === method).map((c) => c.params);

const phone = (id: string, extra: Partial<PairedPhone> = {}): PairedPhone => ({
  id,
  name: "iPhone",
  paired_ms: Date.now() - 3.5 * 86_400_000,
  link: "same_network",
  ...extra,
});

async function openApp(status: Partial<PhoneStatus> = {}, seed: Partial<Parameters<typeof createFakeConnection>[0]> = {}) {
  const conn = createFakeConnection({ ...structuredClone(fixtures), ...seed, phone: status });
  const view = render(() => (
    <ConnectionContext.Provider value={conn}>
      <App />
    </ConnectionContext.Provider>
  ));
  const nav = within(await view.findByRole("navigation", { name: "Sessions" }));
  const devices = nav.getByRole("button", { name: "Devices" });
  /** From wherever the island is, through a phone's tile among the devices. */
  const openPhone = async () => {
    if (view.queryByRole("region", { name: "Devices" }) === null) fireEvent.click(devices);
    await settle();
    await settle();
    fireEvent.click(document.querySelector('.device-tile:has([data-drawing="phone"])')!);
    const further = view.queryByRole("button", { name: "Phone page" });
    if (further !== null) fireEvent.click(further);
  };
  return { ...view, conn, nav, devices, openPhone };
}

async function openPage(status: Partial<PhoneStatus> = {}) {
  const app = await openApp(status);
  await app.openPhone();
  await settle();
  const page = within(app.getByRole("region", { name: "Phone" }));
  const card = (name: string) => within(page.getByRole("region", { name }));
  return { ...app, page, card, code: () => page.queryByRole("img", { name: /code/i }) };
}

const refuse = (conn: FakeConnection, method: string, error: Error) => {
  const request = conn.request.bind(conn);
  conn.request = async (asked, params) => {
    if (asked === method) {
      conn.calls.push({ method: asked, params });
      throw error;
    }
    return request(asked, params);
  };
};

beforeEach(() => localStorage.clear());
afterEach(cleanup);

describe("the phone page in the app", () => {
  it("opens_from_its_row_in_the_devices_list_and_goes_back_there", async () => {
    const { devices, openPhone, conn, nav, queryByRole, getByRole } = await openApp();
    await waitFor(() => expect(queryByRole("region", { name: "Chat" })).not.toBeNull());
    expect(nav.queryByRole("button", { name: "Phone" })).toBeNull();
    fireEvent.click(devices);
    await settle();
    // Naming the phones starts no code.
    expect(callsOf(conn, "phone.pair_start")).toEqual([]);

    await openPhone();
    getByRole("heading", { name: "Phone", level: 1 });
    expect(devices.getAttribute("aria-current")).toBe("page");
    expect(nav.getAllByRole("option").every((o) => o.getAttribute("aria-selected") === "false")).toBe(true);
    expect(queryByRole("region", { name: "Chat" })).toBeNull();
    expect(queryByRole("tablist", { name: /tabs/i })).toBeNull();
    expect(queryByRole("complementary", { name: "Session details" })).toBeNull();

    fireEvent.click(within(getByRole("region", { name: "Phone" })).getByRole("button", { name: "Devices" }));
    getByRole("heading", { name: "Devices", level: 1 });
    expect(queryByRole("region", { name: "Phone" })).toBeNull();
    fireEvent.click(devices);
    expect(devices.hasAttribute("aria-current")).toBe(false);
  });

  it("the_devices_list_names_each_paired_phone", async () => {
    const seen = Date.now() - 60_000;
    const phones = [phone("a"), phone("b", { name: "iPhone mini", link: "away", last_seen_ms: seen })];
    const { devices, getByRole, conn } = await openApp({ phones });
    fireEvent.click(devices);
    await settle();
    const tiles = () => [...getByRole("region", { name: "Devices" }).querySelectorAll(".device-tile")].map((tile) => tile.textContent);
    expect(tiles().slice(-2)).toEqual(["iPhoneOn", "iPhone miniOff"]);
    await conn.request("phone.remove", { phone_id: "a" });
    await conn.request("phone.remove", { phone_id: "b" });
    await settle();
    expect(tiles().at(-1)).toBe("iPhoneSet up");
  });

  it("the_phone_page_leaves_when_a_session_is_selected", async () => {
    const { devices, nav, conn, queryByRole, findByRole } = await openPage();
    const row = nav.getAllByRole("option")[1]!;
    fireEvent.click(row);
    expect(queryByRole("region", { name: "Phone" })).toBeNull();
    expect(devices.hasAttribute("aria-current")).toBe(false);
    expect(row.getAttribute("aria-selected")).toBe("true");
    await findByRole("region", { name: "Chat" });
    expect(callsOf(conn, "phone.pair_stop")).toHaveLength(1);
  });

  it("phone_github_and_the_start_page_take_each_others_place", async () => {
    const { devices, openPhone, nav, queryByRole } = await openApp({}, structuredClone(githubFixtures));
    const shown = () => ["Phone", "GitHub", "New session"].filter((name) => queryByRole("region", { name }) !== null);
    fireEvent.click(nav.getByRole("button", { name: "GitHub" }));
    expect(shown()).toEqual(["GitHub"]);
    await openPhone();
    expect(shown()).toEqual(["Phone"]);
    expect(nav.getByRole("button", { name: "GitHub" }).hasAttribute("aria-current")).toBe(false);
    fireEvent.click(nav.getByRole("button", { name: "GitHub" }));
    expect(shown()).toEqual(["GitHub"]);
    await openPhone();
    fireEvent.click(nav.getAllByRole("button", { name: /^New session in/ })[0]!);
    expect(shown()).toEqual(["New session"]);
    expect(devices.hasAttribute("aria-current")).toBe(false);
    await openPhone();
    expect(shown()).toEqual(["Phone"]);
  });

  it("opens_without_a_project_too", async () => {
    const { openPhone, getByRole } = await openApp({}, { projects: [], sessions: [], threads: [] });
    await openPhone();
    getByRole("region", { name: "Phone" });
  });
});

describe("adding a phone", () => {
  it("the_code_shows_only_while_the_page_is_open", async () => {
    const { conn, code, page, nav } = await openPage();
    expect(callsOf(conn, "phone.pair_start")).toHaveLength(1);
    const paths = code()!.querySelectorAll("path");
    expect(paths).toHaveLength(1);
    // Four modules of quiet on every side of the 53.
    expect(code()!.getAttribute("viewBox")).toBe("-4 -4 61 61");
    page.getByText(/Works once, for the next [45]:\d\d/);
    page.getByText("None yet.");

    fireEvent.click(nav.getAllByRole("option")[1]!);
    await settle();
    expect(callsOf(conn, "phone.pair_stop")).toHaveLength(1);
  });

  it("a_code_already_there_is_not_followed_by_another_with_nobody_there", async () => {
    const { conn, openPhone, findByRole } = await openApp();
    await conn.request("phone.pair_start", {});
    await openPhone();
    await findByRole("img", { name: /code/i });
    await conn.request("phone.pair_stop", {});
    await settle();
    expect(callsOf(conn, "phone.pair_start")).toHaveLength(1);
  });

  it("pairing_joins_the_stars", async () => {
    const { conn, code, page, card } = await openPage();
    const said = document.querySelector(".phone-said")!;
    expect(said.getAttribute("aria-live")).toBe("polite");
    expect(said.textContent).toBe("");
    conn.phoneScans("My iPhone");
    await settle();
    page.getByRole("heading", { name: "Connected" });
    expect(said.textContent).toBe("Connected. My iPhone is paired with this PC.");
    expect(document.querySelector(".phone-stars")?.hasAttribute("data-joining")).toBe(true);
    await waitFor(() => expect(code()).toBeNull());
    card("Your phones").getByText("My iPhone");
    card("Your phones").getByText("Connected now, same network");
    expect(callsOf(conn, "phone.pair_stop")).toHaveLength(0);

    const again = page.getByRole("button", { name: "Add another" });
    again.focus();
    fireEvent.click(again);
    await settle();
    expect(code()).not.toBeNull();
    const cancel = page.getByRole("button", { name: "Cancel" });
    expect(document.activeElement).toBe(cancel);
    fireEvent.click(cancel);
    await settle();
    expect(code()).toBeNull();
    expect(callsOf(conn, "phone.pair_stop")).toHaveLength(1);
    expect(document.activeElement).toBe(page.getByRole("button", { name: "Add another" }));
    // Only a pairing moves; coming back to a phone paired before does not.
    expect(document.querySelector(".phone-stars")?.hasAttribute("data-joining")).toBe(false);
  });

  it("with_reduced_motion_the_stars_are_simply_joined", async () => {
    window.matchMedia = ((media: string) => ({ matches: true, media, addEventListener() {}, removeEventListener() {} })) as never;
    try {
      const { conn, code } = await openPage();
      conn.phoneScans();
      await settle();
      expect(code()).toBeNull();
      expect(document.querySelector(".phone-stars")?.hasAttribute("data-joining")).toBe(false);
    } finally {
      delete (window as { matchMedia?: unknown }).matchMedia;
    }
  });

  it("a_code_that_cannot_be_made_says_why_in_its_place", async () => {
    const app = await openApp();
    refuse(app.conn, "phone.pair_start", new RpcFailure("unavailable", "This PC is offline."));
    await app.openPhone();
    await settle();
    expect(app.getByRole("alert").textContent).toBe("This PC is offline.");
    fireEvent.click(app.getByRole("button", { name: "Try again" }));
    await settle();
    expect(callsOf(app.conn, "phone.pair_start")).toHaveLength(2);
  });

  it("with_the_core_away_no_code_is_shown", async () => {
    const { conn, code, page } = await openPage();
    conn.setState("closed");
    await settle();
    page.getByRole("heading", { name: "Feresa's core is away" });
    expect(code()).toBeNull();
    conn.setState("open");
    await settle();
    expect(code()).not.toBeNull();
  });

  it("with_the_core_away_a_paired_phone_stays_listed_and_nothing_can_be_pressed", async () => {
    const { conn, page, card } = await openPage({
      phones: [phone("a", { last_seen_ms: Date.now() - 150_000 })],
      push_key: { file_name: "Key.p8" },
    });
    conn.setState("closed");
    await settle();
    // It may have gone since; only the last time it was seen is sure.
    card("Your phones").getByText("Last seen 2 minutes ago");
    for (const name of ["Remove iPhone", "Send a test", "Change push key", "Add another"])
      expect((page.getByRole("button", { name }) as HTMLButtonElement).disabled, name).toBe(true);
    conn.setState("open");
    await settle();
    card("Your phones").getByText("Connected now, same network");
  });

  it("a_core_never_reached_leaves_nothing_loading", async () => {
    const { conn, openPhone, getAllByText, container } = await openApp();
    conn.setState("closed");
    await openPhone();
    await settle();
    expect(getAllByText("Not known until Feresa's core answers.")).toHaveLength(2);
    expect(container.querySelector(".phone-page .skeleton")).toBeNull();
  });

  it("a_problem_with_reaching_phones_is_told_in_words", async () => {
    const { page } = await openPage({ problem: "This PC cannot reach the internet." });
    page.getByText("This PC cannot reach the internet.");
  });
});

describe("your phones", () => {
  it("each_says_how_it_is_connected_or_when_it_was_last_seen", async () => {
    const { card } = await openPage({
      phones: [
        phone("a", { name: "One", link: "internet" }),
        phone("b", { name: "Two", link: "relay" }),
        phone("c", { name: "Three", link: "away", last_seen_ms: Date.now() - 5.5 * 60_000 }),
        phone("d", { name: "Four", link: "away" }),
      ],
    });
    const rows = card("Your phones").getAllByRole("listitem").map((row) => row.querySelector("small")!.textContent);
    expect(rows).toEqual([
      "Connected now, over the internet",
      "Connected now, through a relay",
      "Last seen 5 minutes ago",
      "Paired 3 days ago, not seen since",
    ]);
  });

  it("each_says_why_it_gets_no_notifications", async () => {
    const troubles: [NotifyTrouble | undefined, string | undefined][] = [
      [undefined, undefined],
      ["no_key", "It gets no notifications: this device has no push key."],
      ["key_refused", "It gets no notifications: Apple refused the push key."],
      ["denied", "It gets no notifications: they are off for Feresa in its iOS Settings."],
      ["not_asked", "It gets no notifications yet: open Feresa on it and allow them."],
      ["no_token", "It gets no notifications yet: open Feresa on it once."],
      ["apple_away", "It gets no notifications now: this device can't reach Apple. It keeps trying."],
      ["switched_off", "Notifications are switched off in Feresa on it."],
    ];
    const phones = troubles.map(([trouble], at) => phone(`${at}`, { notify_trouble: trouble }));
    const { conn, card } = await openPage({ phones, push_key: { file_name: "Key.p8" } });
    const said = () => card("Your phones").getAllByRole("listitem").map((row) => row.querySelectorAll("small")[1]);
    expect(said().map((it) => it?.textContent)).toEqual(troubles.map(([, words]) => words));
    // What the owner chose is no warning.
    expect(said().map((it) => it?.classList.contains("phone-warn"))).toEqual([undefined, ...Array(6).fill(true), false]);

    conn.emit("phone.changed", { phones: [phone("1")], push_key: { file_name: "Key.p8" } });
    await settle();
    expect(said()).toEqual([undefined]);
  });

  it("the_devices_page_warns_of_a_phone_it_cannot_notify", async () => {
    const phones = [
      phone("a", { notify_trouble: "no_key" }),
      phone("b", { notify_trouble: "apple_away", link: "away" }),
      phone("c", { notify_trouble: "switched_off" }),
      phone("d", { notify_trouble: "no_key", files: { count: 1, to: "iPhone", state: { type: "sending", sent: 1, total: 2 } } }),
      phone("e"),
    ];
    const { conn, devices, getByRole, queryByRole } = await openApp({ phones });
    fireEvent.click(devices);
    await settle();
    const subs = () => [...document.querySelectorAll<HTMLElement>('.device-tile:has([data-drawing="phone"]) .device-sub')];
    expect(subs().map((it) => it.textContent)).toEqual([
      "Can't notify it: no push key",
      "Can't notify it: Apple not reached",
      "On",
      "Sending",
      "On",
    ]);
    expect(subs().map((it) => it.dataset.warn !== undefined)).toEqual([true, true, false, false, false]);

    // What the iPhone tells its owner to press.
    fireEvent.click(document.querySelector('.device-tile:has([data-drawing="phone"])')!);
    const dialog = within(getByRole("dialog"));
    dialog.getByText("It gets no notifications: this device has no push key.");
    fireEvent.click(dialog.getByRole("button", { name: "Choose a key" }));
    expect(queryByRole("dialog")).toBeNull();
    within(getByRole("region", { name: "Phone" })).getByRole("button", { name: "Choose a key" });

    fireEvent.click(devices);
    await settle();
    const push_key = { file_name: "Key.p8", problem: "Apple refused this key. It may have been revoked." };
    conn.emit("phone.changed", { phones: [phone("a", { notify_trouble: "key_refused" })], push_key });
    await settle();
    expect(subs().map((it) => it.textContent)).toEqual(["Can't notify it: Apple refused the key"]);
    fireEvent.click(document.querySelector('.device-tile:has([data-drawing="phone"])')!);
    within(getByRole("dialog")).getByText("It gets no notifications. Apple refused this key. It may have been revoked.");
  });

  it("a_change_to_a_phone_keeps_its_row", async () => {
    const { conn, page } = await openPage({ phones: [phone("a")] });
    const remove = page.getByRole("button", { name: "Remove iPhone" });
    remove.focus();
    conn.emit("phone.changed", { phones: [phone("a", { link: "relay" })] });
    await settle();
    expect(document.activeElement).toBe(remove);
  });

  it("remove_asks_first", async () => {
    const { conn, page, card, getByRole, queryByRole, code } = await openPage({ phones: [phone("a")] });
    expect(code()).toBeNull();
    fireEvent.click(page.getByRole("button", { name: "Remove iPhone" }));
    const dialog = within(getByRole("dialog", { name: "Remove “iPhone”?" }));
    expect(callsOf(conn, "phone.remove")).toHaveLength(0);
    fireEvent.click(dialog.getByRole("button", { name: "Cancel" }));
    expect(callsOf(conn, "phone.remove")).toHaveLength(0);

    fireEvent.click(page.getByRole("button", { name: "Remove iPhone" }));
    fireEvent.click(within(getByRole("dialog")).getByRole("button", { name: "Remove" }));
    await settle();
    expect(callsOf(conn, "phone.remove")).toEqual([{ phone_id: "a" }]);
    expect(queryByRole("dialog")).toBeNull();
    card("Your phones").getByText("None yet.");
    expect(code()).not.toBeNull();
    // Its button is gone, so the keyboard stays in the card it was in.
    expect(document.activeElement).toBe(page.getByRole("heading", { name: "Your phones" }));
  });
});

describe("the push key", () => {
  const choose = async (page: { getByRole: ReturnType<typeof within>["getByRole"] }, name: string, path?: string) => {
    fireEvent.click(page.getByRole("button", { name }));
    expect(pickRequest()).toMatchObject({ kind: "files", one: { title: "Choose a push key" } });
    pickRequest()!.answer(path === undefined ? [] : [path]);
    await settle();
  };

  it("a_named_key_is_taken_at_once", async () => {
    const { conn, page, card } = await openPage({ phones: [phone("a")] });
    card("Notifications").getByText("Your iPhone gets no notifications until you choose a push key");
    const steps = within(card("Notifications").getByRole("list", { name: "How to get a push key" })).getAllByRole("listitem");
    expect(steps.map((step) => step.textContent)).toEqual([
      "Sign in to developer.apple.com and open Certificates, Identifiers & Profiles, then Keys.",
      "Press +, give the key a name and tick Apple Push Notifications service (APNs).",
      "Press Configure and choose Sandbox & Production, then save, continue and Register.",
      "Download the .p8 file. Apple gives it only once, so keep it.",
      "Press Choose a key here and pick that file.",
    ]);
    expect(page.queryByRole("button", { name: "Send a test" })).toBeNull();
    await choose(page, "Choose a key", "C:\\Keys\\AuthKey_AB12CD34EF.p8");
    expect(callsOf(conn, "phone.set_push_key")).toEqual([{ path: "C:\\Keys\\AuthKey_AB12CD34EF.p8" }]);
    card("Notifications").getByText("AuthKey_AB12CD34EF.p8");
    expect(card("Notifications").queryByRole("list")).toBeNull();
    expect(page.queryByRole("textbox", { name: "Key ID" })).toBeNull();
  });

  it("choosing_nothing_changes_nothing", async () => {
    const { conn, page } = await openPage();
    await choose(page, "Choose a key");
    expect(callsOf(conn, "phone.set_push_key")).toEqual([]);
  });

  it("a_renamed_key_asks_for_its_key_id", async () => {
    const { conn, page, card } = await openPage({ push_key: { file_name: "Old.p8" } });
    await choose(page, "Change push key", "C:\\Keys\\Feresa Push Key.p8");
    expect(callsOf(conn, "phone.set_push_key")).toEqual([]);
    const field = page.getByRole("textbox", { name: "Key ID" }) as HTMLInputElement;
    expect(document.activeElement).toBe(field);
    fireEvent.input(field, { target: { value: "short" } });
    fireEvent.keyDown(field, { key: "Enter" });
    expect(field.getAttribute("aria-invalid")).toBe("true");
    page.getByText("A Key ID is 10 letters or digits.");
    expect(callsOf(conn, "phone.set_push_key")).toEqual([]);

    fireEvent.input(field, { target: { value: " ab12cd34ef " } });
    fireEvent.keyDown(field, { key: "Enter" });
    await settle();
    expect(callsOf(conn, "phone.set_push_key")).toEqual([{ path: "C:\\Keys\\Feresa Push Key.p8", key_id: "AB12CD34EF" }]);
    expect(page.queryByRole("textbox")).toBeNull();
    card("Notifications").getByText("Feresa Push Key.p8");
    expect(document.activeElement).toBe(page.getByRole("button", { name: "Change push key" }));
  });

  it("the_core_asking_for_the_key_id_shows_the_field_too", async () => {
    const { conn, page } = await openPage();
    refuse(conn, "phone.set_push_key", new RpcFailure("bad_request", "Give the Key ID of this key."));
    await choose(page, "Choose a key", "C:\\Keys\\AuthKey_AB12CD34EF.p8");
    page.getByRole("textbox", { name: "Key ID" });
    expect(page.queryByRole("alert")).toBeNull();
    fireEvent.keyDown(page.getByRole("textbox"), { key: "Escape" });
    expect(page.queryByRole("textbox")).toBeNull();
  });

  it("a_file_that_is_no_key_says_so_in_place", async () => {
    const { conn, page, card } = await openPage();
    refuse(conn, "phone.set_push_key", new RpcFailure("bad_request", "That file is not a push key."));
    await choose(page, "Choose a key", "C:\\Keys\\AuthKey_AB12CD34EF.p8");
    expect(card("Notifications").getByRole("alert").textContent).toBe("That file is not a push key.");
  });

  it("a_refused_push_key_says_why", async () => {
    const problem = "Apple refused this key. It may have been revoked.";
    const { conn, card, page } = await openPage({ phones: [phone("a")], push_key: { file_name: "Key.p8", problem } });
    card("Notifications").getByText(problem);
    fireEvent.click(page.getByRole("button", { name: "Send a test" }));
    await settle();
    // The same words are not said twice.
    expect(card("Notifications").getAllByText(problem)).toHaveLength(1);
    conn.emit("phone.changed", { phones: [phone("a")], push_key: { file_name: "Key.p8" } });
    await settle();
    card("Notifications").getByText("Lets this PC notify your iPhone");
  });

  it("a_test_says_it_was_sent_and_needs_a_phone", async () => {
    const { conn, page, card } = await openPage({ push_key: { file_name: "Key.p8" } });
    fireEvent.click(page.getByRole("button", { name: "Send a test" }));
    await settle();
    card("Notifications").getByText("Add your iPhone first, then send it a test.");
    expect(callsOf(conn, "phone.test_push")).toEqual([]);
    conn.phoneScans();
    await settle();
    fireEvent.click(page.getByRole("button", { name: "Send a test" }));
    await settle();
    expect(callsOf(conn, "phone.test_push")).toHaveLength(1);
    card("Notifications").getByText("Sent. Your iPhone shows it in a moment.");
  });
});
