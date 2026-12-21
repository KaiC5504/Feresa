import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { createRoot, createSignal } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import type { HelloResult } from "../protocol/HelloResult";
import { createRestoredNotice, restoredMessage } from "./restored";

vi.mock("../chat/ChatView", () => ({ ChatView: () => document.createElement("div") }));

const at = (day: number, hours: number, minutes: number) => new Date(2026, 11, day, hours, minutes).getTime();

function hello(restored_from_ms?: number): HelloResult {
  return { protocol_version: 2, core_version: "test", dev: true, restored_from_ms };
}

beforeEach(() => localStorage.clear());
afterEach(cleanup);

describe("restored", () => {
  it("says_when_the_backup_was_made", () => {
    const now = new Date(at(20, 15, 54));
    expect(restoredMessage(at(20, 15, 30), now)).toBe(
      "Feresa's data was missing, so it was restored from the backup made at 15:30.",
    );
    expect(restoredMessage(at(18, 9, 5), now)).toBe(
      "Feresa's data was missing, so it was restored from the backup made on 18 Dec at 09:05.",
    );
  });

  it("shows_until_dismissed_and_stays_dismissed_for_that_backup", () => {
    createRoot((dispose) => {
      const [said, setSaid] = createSignal<HelloResult>();
      const notice = createRestoredNotice(said);
      expect(notice.message()).toBeUndefined();
      setSaid(hello());
      expect(notice.message()).toBeUndefined();

      setSaid(hello(at(20, 15, 30)));
      expect(notice.message()).toContain("restored from the backup made");
      notice.dismiss();
      expect(notice.message()).toBeUndefined();
      expect(createRestoredNotice(said).message()).toBeUndefined();

      setSaid(hello(at(20, 16, 0)));
      expect(notice.message()).toContain("restored from the backup made");
      dispose();
    });
  });

  it("the_window_shows_it_over_the_chat", () => {
    const conn = createFakeConnection({ projects: [], sessions: [], threads: [], snapshots: {} });
    const restored = hello(at(20, 15, 30));
    const view = render(() => (
      <ConnectionContext.Provider value={Object.assign(conn, { hello: () => restored })}>
        <App />
      </ConnectionContext.Provider>
    ));
    const notice = within(view.getByRole("alert"));
    notice.getByText(restoredMessage(at(20, 15, 30)));
    fireEvent.click(notice.getByRole("button", { name: "Dismiss" }));
    expect(view.queryByRole("alert")).toBeNull();
  });
});
