import { cleanup, fireEvent, within } from "@solidjs/testing-library";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { settle, stubLayout } from "../chat/testing";
import { RpcFailure } from "../client/connection";
import { FAKE_PIN } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import { withSkill } from "../dev/skill";
import { called, open, type Seed } from "../devices/testing";

beforeAll(stubLayout);
beforeEach(() => {
  localStorage.clear();
  localStorage.setItem("feresa.panel", "hidden");
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  document.documentElement.removeAttribute("style");
});

type View = Awaited<ReturnType<typeof open>>["view"];

const token = (name: string) => document.documentElement.style.getPropertyValue(name);
const dialog = (view: View) => view.queryByRole("dialog", { name: "Settings" });
const openSettings = (view: View) => {
  const button = view.getByRole("button", { name: "Settings" });
  button.focus();
  fireEvent.click(button);
  return view.getByRole("dialog", { name: "Settings" });
};

describe("the settings", () => {
  it("open over the chat with the keyboard in them, and Escape gives it back", async () => {
    const { view } = await open();
    const settings = openSettings(view);
    expect(document.activeElement).toBe(within(settings).getByRole("button", { name: "Appearance" }));
    expect(view.getByRole("textbox", { name: "Message" })).toBeTruthy();
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    await settle();
    expect(dialog(view)).toBeNull();
    expect(document.activeElement).toBe(view.getByRole("button", { name: "Settings" }));
  });

  it("close by the X and by a press on the dimmed page", async () => {
    const { view } = await open();
    fireEvent.click(within(openSettings(view)).getByRole("button", { name: "Close" }));
    expect(dialog(view)).toBeNull();
    const settings = openSettings(view);
    const later = performance.now() + 1_000;
    vi.spyOn(performance, "now").mockReturnValue(later);
    fireEvent.pointerDown(settings);
    expect(dialog(view)).not.toBeNull();
    fireEvent.pointerDown(settings.parentElement!);
    expect(dialog(view)).toBeNull();
  });

  it("leave the page behind them as it was", async () => {
    const { view } = await open();
    fireEvent.click(view.getByRole("button", { name: "Devices" }));
    await settle();
    const page = document.querySelector(".devices-page");
    expect(page).not.toBeNull();
    fireEvent.click(within(openSettings(view)).getByRole("button", { name: "Close" }));
    expect(document.querySelector(".devices-page")).toBe(page);
    expect(view.getByRole("button", { name: "Devices" }).getAttribute("aria-current")).toBe("page");
  });

  it("go from one category to the other", async () => {
    const { view } = await open();
    const settings = within(openSettings(view));
    fireEvent.click(settings.getByRole("button", { name: "Skills" }));
    await settle();
    expect(settings.getByRole("button", { name: "Skills" }).getAttribute("aria-current")).toBe("page");
    expect(settings.getByRole("heading", { name: "Skills" })).toBeTruthy();
    expect(settings.queryByRole("group", { name: "Preview" })).toBeNull();
    fireEvent.click(settings.getByRole("button", { name: "Appearance" }));
    expect(settings.getByRole("group", { name: "Preview" })).toBeTruthy();
  });

  it("change the font and the size, and all of it back", async () => {
    const { view } = await open();
    const settings = within(openSettings(view));
    expect(settings.queryByRole("button", { name: "Back to defaults" })).toBeNull();
    const chat = settings.getByRole("radiogroup", { name: "Chat" });
    fireEvent.click(chat.querySelector('[aria-label="Inter"]')!);
    fireEvent.click(settings.getByRole("button", { name: "Code text size: larger" }));
    await vi.waitFor(() => expect(token("--font-ui")).toContain("Inter"));
    expect(token("--fs-code")).toBe("13px");
    fireEvent.click(settings.getByRole("button", { name: "Back to defaults" }));
    await vi.waitFor(() => expect(token("--font-ui")).toBe(""));
    expect(token("--fs-code")).toBe("");
  });

  it("zoom with Ctrl and plus, minus and 0, held down too, wherever the keyboard is", async () => {
    const { view } = await open();
    const box = view.getByRole("textbox", { name: "Message" });
    const zoom = () => (JSON.parse(localStorage.getItem("feresa.appearance") ?? "{}") as { zoom?: number }).zoom ?? 1;
    expect(fireEvent.keyDown(box, { code: "Equal", key: "=", ctrlKey: true })).toBe(false);
    fireEvent.keyDown(box, { code: "NumpadAdd", key: "+", ctrlKey: true, repeat: true });
    expect(zoom()).toBe(1.25);
    fireEvent.keyDown(openSettings(view), { code: "Minus", key: "-", ctrlKey: true });
    expect(zoom()).toBe(1.1);
    fireEvent.keyDown(box, { code: "Digit0", key: "0", ctrlKey: true });
    expect(zoom()).toBe(1);
    expect(fireEvent.keyDown(box, { code: "Equal", key: "=" })).toBe(true);
    expect(zoom()).toBe(1);
  });
});

describe("how the owner approves a skill", () => {
  async function skills(skillLock: Seed["skillLock"]) {
    const toFront = vi.fn(async () => {});
    const { view, conn } = await open({ skillLock }, "toast", { toFront, onToast: () => () => {}, onQuit: () => () => {}, notify: async () => {} });
    const all = within(openSettings(view));
    fireEvent.click(all.getByRole("button", { name: "Skills" }));
    await settle();
    const radio = (name: string) => all.getByRole<HTMLInputElement>("radio", { name });
    const button = (name: string) => all.getByRole<HTMLButtonElement>("button", { name });
    const field = (name: string) => all.getByLabelText<HTMLInputElement>(name);
    const type = (name: string, text: string) => fireEvent.input(field(name), { target: { value: text } });
    const sent = () => called(conn, "skill.set_lock").map(({ params }) => params);
    /** Has the next change wait until it is let go or refused. */
    const hold = () => {
      const request = conn.request.bind(conn);
      let go = () => {};
      let refuse = (_: string) => {};
      conn.request = ((name, params) =>
        name !== "skill.set_lock"
          ? request(name, params)
          : new Promise((resolve, reject) => {
              go = () => resolve(request(name, params));
              refuse = (why) => reject(new RpcFailure("conflict", why));
            })) as typeof request;
      return { go: () => go(), refuse: (why: string) => refuse(why) };
    };
    return { view, conn, all, radio, button, field, type, sent, hold, toFront };
  }

  it("says that there is nothing to set up without a skill lock", async () => {
    const { all } = await skills("absent");
    all.getByText("This PC has no skill lock, so Claude proposes no skills here.");
    expect(all.queryByRole("radio")).toBeNull();
  });

  it("says why the lock cannot be read, and reads it again", async () => {
    const { view, conn } = await open({ skillLock: "button" });
    const request = conn.request.bind(conn);
    conn.request = (name, params) =>
      name === "skill.lock" ? Promise.reject(new RpcFailure("internal", "The skill lock did not answer.")) : request(name, params);
    const all = within(openSettings(view));
    fireEvent.click(all.getByRole("button", { name: "Skills" }));
    await settle();
    all.getByText("The skill lock did not answer.");
    conn.request = request;
    fireEvent.click(all.getByRole("button", { name: "Try again" }));
    await settle();
    expect(all.getByRole<HTMLInputElement>("radio", { name: "Just the button" }).checked).toBe(true);
  });

  it("is set up with a PIN typed twice, which Windows asks about", async () => {
    const { all, view, button, field, type, sent, hold, toFront, radio } = await skills("unset");
    all.getByText("Windows asks for your permission this one time.");
    for (const name of ["New PIN", "Repeat the new PIN"]) {
      expect(field(name).type).toBe("password");
      expect(field(name).autocomplete).toBe("off");
    }
    expect(all.queryByLabelText("Current PIN")).toBeNull();
    expect(button("Set up").disabled).toBe(true);
    type("New PIN", "abcdef");
    type("Repeat the new PIN", "abcdeg");
    fireEvent.click(button("Set up"));
    all.getByText("The two new PINs are not the same.");
    expect(document.activeElement).toBe(field("Repeat the new PIN"));
    expect(sent()).toEqual([]);

    const held = hold();
    type("Repeat the new PIN", "abcdef");
    fireEvent.keyDown(field("Repeat the new PIN"), { key: "Enter" });
    await settle();
    all.getByText("Windows asks for your permission now.");
    expect(button("Close").disabled).toBe(true);
    expect(button("Appearance").disabled).toBe(true);
    fireEvent.keyDown(document.querySelector(".settings")!, { key: "Escape" });
    expect(dialog(view)).not.toBeNull();
    expect(toFront).not.toHaveBeenCalled();
    held.go();
    await settle();
    await settle();
    expect(sent()).toEqual([{ proof: "pin", pin: "abcdef", reset: false }]);
    expect(toFront).toHaveBeenCalledOnce();
    expect(dialog(view)).not.toBeNull();
    button("Change PIN");
    expect(all.queryByLabelText("New PIN")).toBeNull();
    expect(document.activeElement).toBe(radio("With a PIN"));
  });

  it("is set up with the button alone, without a PIN", async () => {
    const { all, button, radio, sent, toFront } = await skills("unset");
    fireEvent.click(radio("Just the button"));
    expect(all.queryByLabelText("New PIN")).toBeNull();
    fireEvent.click(button("Set up"));
    await settle();
    expect(sent()).toEqual([{ proof: "button", reset: false }]);
    expect(toFront).toHaveBeenCalledOnce();
    expect(all.queryByRole("button", { name: "Set up" })).toBeNull();
    expect(all.queryByRole("button", { name: "Forgot it?" })).toBeNull();
  });

  it("comes to the front and says so when the owner declined, with the PIN gone", async () => {
    const { all, button, field, type, hold, toFront } = await skills("unset");
    const held = hold();
    type("New PIN", "abcdef");
    type("Repeat the new PIN", "abcdef");
    fireEvent.click(button("Set up"));
    held.refuse("You declined the Windows prompt, so nothing changed.");
    await settle();
    await settle();
    all.getByText("You declined the Windows prompt, so nothing changed.");
    expect(toFront).toHaveBeenCalledOnce();
    expect(field("New PIN").value).toBe("");
    expect(field("Repeat the new PIN").value).toBe("");
    expect(document.activeElement).toBe(field("New PIN"));
    expect(button("Close").disabled).toBe(false);
  });

  it("changes the PIN for who knows the one until now, without Windows", async () => {
    const { all, button, field, type, sent, toFront, hold } = await skills("pin");
    fireEvent.click(button("Change PIN"));
    await settle();
    expect(document.activeElement).toBe(field("Current PIN"));
    const fill = (current: string) => {
      type("Current PIN", current);
      type("New PIN", "abcdef");
      type("Repeat the new PIN", "abcdef");
      fireEvent.click(button("Change PIN"));
    };
    fill("135791");
    await settle();
    all.getByText("That is not the PIN. 4 tries left.");
    expect(field("Current PIN").value).toBe("");
    const held = hold();
    fill(FAKE_PIN);
    await settle();
    expect(all.queryByText(/^Windows asks/)).toBeNull();
    held.go();
    await settle();
    await settle();
    expect(sent().at(-1)).toEqual({ proof: "pin", pin: "abcdef", current_pin: FAKE_PIN, reset: false });
    all.getByText("Saved. Each skill's card asks for this PIN now.");
    expect(all.queryByLabelText("Current PIN")).toBeNull();
    expect(toFront).not.toHaveBeenCalled();
  });

  it("is set up again by an owner who forgot the PIN", async () => {
    const { all, button, type, sent, toFront } = await skills("pin");
    fireEvent.click(button("Forgot it?"));
    all.getByText("Windows asks for your permission this one time.");
    expect(all.queryByLabelText("Current PIN")).toBeNull();
    type("New PIN", "abcdef");
    type("Repeat the new PIN", "abcdef");
    fireEvent.click(button("Set up again"));
    await settle();
    expect(sent()).toEqual([{ proof: "pin", pin: "abcdef", reset: true }]);
    expect(toFront).toHaveBeenCalledOnce();
    button("Change PIN");
  });

  it("goes over to the button only with the PIN until now", async () => {
    const { all, button, radio, type, sent, toFront } = await skills("pin");
    expect(radio("With a PIN").checked).toBe(true);
    fireEvent.click(radio("Just the button"));
    expect(button("Use just the button").disabled).toBe(true);
    expect(sent()).toEqual([]);
    fireEvent.click(button("Cancel"));
    expect(radio("With a PIN").checked).toBe(true);
    expect(all.queryByLabelText("Current PIN")).toBeNull();
    fireEvent.click(radio("Just the button"));
    type("Current PIN", FAKE_PIN);
    fireEvent.click(button("Use just the button"));
    await settle();
    expect(sent()).toEqual([{ proof: "button", current_pin: FAKE_PIN, reset: false }]);
    expect(toFront).not.toHaveBeenCalled();
    all.getByText("Saved. The button alone approves a skill now.");
  });

  it("goes over to a PIN with only the new one", async () => {
    const { all, button, radio, type, sent, toFront } = await skills("button");
    fireEvent.click(radio("With a PIN"));
    expect(all.queryByLabelText("Current PIN")).toBeNull();
    type("New PIN", "abcdef");
    type("Repeat the new PIN", "abcdef");
    fireEvent.click(button("Use this PIN"));
    await settle();
    expect(sent()).toEqual([{ proof: "pin", pin: "abcdef", reset: false }]);
    expect(toFront).not.toHaveBeenCalled();
  });

  it("leaves the settings from the one picked of the last ways", async () => {
    const { view, radio } = await skills("button");
    const last = radio("Just the button");
    last.focus();
    expect(fireEvent.keyDown(last, { key: "Tab" })).toBe(false);
    expect(document.activeElement).toBe(within(dialog(view)!).getByRole("button", { name: "Appearance" }));
    fireEvent.keyDown(document.activeElement!, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(last);
  });

  it("opens from a skill's card that cannot be approved yet, which then asks for the PIN", async () => {
    const { view } = await open(withSkill(fixtures, "unset"));
    await settle();
    fireEvent.click(view.getByRole("button", { name: "Set up approving…" }));
    const all = within(view.getByRole("dialog", { name: "Settings" }));
    expect(document.activeElement).toBe(all.getByRole("button", { name: "Skills" }));
    await settle();
    fireEvent.input(all.getByLabelText("New PIN"), { target: { value: "abcdef" } });
    fireEvent.input(all.getByLabelText("Repeat the new PIN"), { target: { value: "abcdef" } });
    fireEvent.click(all.getByRole("button", { name: "Set up" }));
    await settle();
    await settle();
    fireEvent.click(all.getByRole("button", { name: "Close" }));
    expect(view.queryByRole("button", { name: "Set up approving…" })).toBeNull();
    fireEvent.input(view.getByPlaceholderText("PIN"), { target: { value: "abcdef" } });
    fireEvent.click(view.getByRole("button", { name: "Approve" }));
    await settle();
    view.getByText("Approved for all projects. New sessions can use it.");
  });
});
