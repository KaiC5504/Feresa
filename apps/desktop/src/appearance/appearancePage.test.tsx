import { cleanup, fireEvent } from "@solidjs/testing-library";
import { afterEach, beforeAll, beforeEach, expect, it, vi } from "vitest";
import { settle, stubLayout } from "../chat/testing";
import { open } from "../devices/testing";

beforeAll(stubLayout);
beforeEach(() => {
  localStorage.clear();
  localStorage.setItem("feresa.panel", "hidden");
});
afterEach(() => {
  cleanup();
  document.documentElement.removeAttribute("style");
});

const token = (name: string) => document.documentElement.style.getPropertyValue(name);

it("opens beside Devices, and Escape leads back to the chat", async () => {
  const { view } = await open();
  const button = view.getByRole("button", { name: "Appearance" });
  fireEvent.click(button);
  const page = view.getByRole("region", { name: "Appearance" });
  expect(button.getAttribute("aria-current")).toBe("page");
  fireEvent.keyDown(page, { key: "Escape" });
  await settle();
  expect(view.queryByRole("region", { name: "Appearance" })).toBeNull();
  expect(view.getByRole("textbox", { name: "Message" })).toBeTruthy();
});

it("gives way to Devices, and comes in its place", async () => {
  const { view } = await open();
  fireEvent.click(view.getByRole("button", { name: "Appearance" }));
  fireEvent.click(view.getByRole("button", { name: "Devices" }));
  await settle();
  expect(view.queryByRole("region", { name: "Appearance" })).toBeNull();
  fireEvent.click(view.getByRole("button", { name: "Appearance" }));
  expect(view.getByRole("region", { name: "Appearance" })).toBeTruthy();
});

it("changes the font and the size, and all of it back", async () => {
  const { view } = await open();
  fireEvent.click(view.getByRole("button", { name: "Appearance" }));
  expect(view.queryByRole("button", { name: "Back to defaults" })).toBeNull();
  const chat = view.getByRole("radiogroup", { name: "Chat" });
  fireEvent.click(chat.querySelector('[aria-label="Inter"]')!);
  fireEvent.click(view.getByRole("button", { name: "Code text size: larger" }));
  await vi.waitFor(() => expect(token("--font-ui")).toContain("Inter"));
  expect(token("--fs-code")).toBe("13px");
  fireEvent.click(view.getByRole("button", { name: "Back to defaults" }));
  await vi.waitFor(() => expect(token("--font-ui")).toBe(""));
  expect(token("--fs-code")).toBe("");
});

it("zooms with Ctrl and plus, minus and 0, held down too, wherever the keyboard is", async () => {
  const { view } = await open();
  const box = view.getByRole("textbox", { name: "Message" });
  const zoom = () => (JSON.parse(localStorage.getItem("feresa.appearance") ?? "{}") as { zoom?: number }).zoom ?? 1;
  expect(fireEvent.keyDown(box, { code: "Equal", key: "=", ctrlKey: true })).toBe(false);
  fireEvent.keyDown(box, { code: "NumpadAdd", key: "+", ctrlKey: true, repeat: true });
  expect(zoom()).toBe(1.25);
  fireEvent.keyDown(box, { code: "Minus", key: "-", ctrlKey: true });
  expect(zoom()).toBe(1.1);
  fireEvent.keyDown(box, { code: "Digit0", key: "0", ctrlKey: true });
  expect(zoom()).toBe(1);
  expect(fireEvent.keyDown(box, { code: "Equal", key: "=" })).toBe(true);
  expect(zoom()).toBe(1);
});
