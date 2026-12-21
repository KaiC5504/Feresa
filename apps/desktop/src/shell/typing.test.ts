import { afterEach, describe, expect, it } from "vitest";
import { hidePointerWhileTyping } from "./typing";

let stop: (() => void) | undefined;

afterEach(() => {
  stop?.();
  stop = undefined;
  document.body.innerHTML = "";
});

async function start(systemHides: boolean) {
  stop = hidePointerWhileTyping(() => Promise.resolve(systemHides));
  await Promise.resolve();
  document.body.innerHTML = `<textarea></textarea><input type="checkbox"><button>Send</button>`;
}

const typing = () => document.documentElement.hasAttribute("data-typing");

function key(selector: string, init: KeyboardEventInit = {}) {
  document.querySelector(selector)!.dispatchEvent(new KeyboardEvent("keydown", { key: "a", bubbles: true, ...init }));
}

const pointer = (type: string, screenX: number, screenY: number) =>
  window.dispatchEvent(new MouseEvent(type, { screenX, screenY, bubbles: true }));

describe("pointer while typing", () => {
  it("hides_from_a_key_typed_in_a_text_field_until_the_pointer_moves", async () => {
    await start(true);
    pointer("pointermove", 10, 10);

    key("textarea");
    expect(typing()).toBe(true);

    pointer("pointermove", 11, 10);
    expect(typing()).toBe(false);
  });

  it("stays_hidden_through_a_move_that_does_not_move", async () => {
    await start(true);
    pointer("pointermove", 10, 10);
    key("textarea");

    pointer("pointermove", 10, 10);
    expect(typing()).toBe(true);
  });

  it("shows_again_on_a_press", async () => {
    await start(true);
    key("textarea");

    pointer("pointerdown", 10, 10);
    expect(typing()).toBe(false);
  });

  it("leaves_shortcuts_and_keys_outside_text_fields_alone", async () => {
    await start(true);

    key("textarea", { ctrlKey: true });
    key("textarea", { key: "Alt", altKey: true });
    key("input[type=checkbox]", { key: " " });
    key("button", { key: "Enter" });
    expect(typing()).toBe(false);
  });

  it("does_nothing_when_windows_does_not_hide_the_pointer", async () => {
    await start(false);

    key("textarea");
    expect(typing()).toBe(false);
  });
});
