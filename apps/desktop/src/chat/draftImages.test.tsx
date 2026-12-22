import "fake-indexeddb/auto";
import { cleanup, fireEvent } from "@solidjs/testing-library";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { RpcFailure } from "../client/connection";
import { CHAT_THREAD_ID } from "../dev/chatFixtures";
import type { FileDrag } from "../shell/host";
import { forgetHeldImages, keepFiles, keepImages, loadFiles, loadImages } from "./draftImages";
import { chatDraftKey, returnDraft, takeReturned } from "./drafts";
import { renderChat, settle, stubLayout } from "./testing";

const host = vi.hoisted(() => ({ drag: undefined as undefined | ((drag: FileDrag) => void) }));
vi.mock("../shell/host", () => ({
  detectHost: () => ({
    onFileDrag(handler: (drag: FileDrag) => void) {
      host.drag = handler;
      return () => {};
    },
    describeDropped: async (path: string) => (path.endsWith("docs") ? { kind: "folder" } : { kind: "file" }),
  }),
}));

const KEY = chatDraftKey(CHAT_THREAD_ID);
let idles = 0;
/** Long enough for the file reader, then until the database has made every save and load before it: it takes them in order. */
const idle = async () => {
  await new Promise((resolve) => setTimeout(resolve, 50));
  const unread = `idle.${++idles}`;
  await Promise.all([loadImages(unread), loadFiles(unread)]);
};

beforeAll(stubLayout);
afterEach(async () => {
  cleanup();
  localStorage.clear();
  keepImages(KEY, []);
  keepFiles(KEY, []);
  await idle();
  forgetHeldImages();
});

const sends = (view: ReturnType<typeof renderChat>) =>
  view.conn.calls.filter((c) => c.method === "thread.send").map((c) => c.params);

const box = (view: ReturnType<typeof renderChat>) => view.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement;

async function paste(view: ReturnType<typeof renderChat>, name = "shot.png") {
  const file = new File([new Uint8Array([137, 80, 78, 71])], name, { type: "image/png" });
  fireEvent.paste(box(view), { clipboardData: { files: [file], items: [], types: ["Files"], getData: () => "" } });
  await idle();
  await settle();
}

function type(view: ReturnType<typeof renderChat>, value: string) {
  const input = box(view);
  input.value = value;
  input.setSelectionRange(value.length, value.length);
  fireEvent.input(input);
}

/** What a new window finds: the database, and nothing held in memory. */
function restart() {
  cleanup();
  forgetHeldImages();
}

describe("images in a draft", () => {
  it("pasted_images_are_there_in_the_first_frame_after_switching_back", async () => {
    let view = renderChat();
    await settle();
    await paste(view);
    view.getByRole("button", { name: "Remove shot.png" });
    cleanup();

    view = renderChat();
    view.getByRole("button", { name: "Remove shot.png" });
  });

  it("pasted_images_survive_a_restart_and_go_with_the_message", async () => {
    let view = renderChat();
    await settle();
    await paste(view);
    type(view, "Like this");
    await idle();
    restart();

    view = renderChat();
    expect(box(view).value).toBe("Like this");
    await idle();
    await settle();
    view.getByRole("button", { name: "Remove shot.png" });
    fireEvent.keyDown(box(view), { key: "Enter" });
    await settle();
    expect(sends(view)).toEqual([
      { thread_id: "chat-thread", text: "Like this", images: [{ media_type: "image/png", data_base64: "iVBORw==" }], mentions: [] },
    ]);
  });

  it("a_send_while_the_images_load_waits_for_them", async () => {
    let view = renderChat();
    await settle();
    await paste(view);
    type(view, "Like this");
    await idle();
    restart();

    view = renderChat();
    expect(view.queryByRole("button", { name: "Remove shot.png" })).toBeNull();
    fireEvent.keyDown(box(view), { key: "Enter" });
    expect(sends(view)).toEqual([]);
    await idle();
    await settle();
    expect(sends(view)).toEqual([
      { thread_id: "chat-thread", text: "Like this", images: [{ media_type: "image/png", data_base64: "iVBORw==" }], mentions: [] },
    ]);
  });

  it("sent_images_leave_the_draft", async () => {
    let view = renderChat();
    await settle();
    await paste(view);
    fireEvent.keyDown(box(view), { key: "Enter" });
    await settle();
    expect(sends(view)).toHaveLength(1);
    await idle();
    forgetHeldImages();
    expect(await loadImages(KEY)).toEqual([]);
    cleanup();

    view = renderChat();
    expect(view.queryByRole("button", { name: "Remove shot.png" })).toBeNull();
  });

  it("removing_an_image_removes_it_from_the_kept_draft", async () => {
    let view = renderChat();
    await settle();
    await paste(view, "one.png");
    await paste(view, "two.png");
    fireEvent.click(view.getByRole("button", { name: "Remove one.png" }));
    await idle();
    restart();

    view = renderChat();
    await idle();
    await settle();
    view.getByRole("button", { name: "Remove two.png" });
    expect(view.queryByRole("button", { name: "Remove one.png" })).toBeNull();

    fireEvent.click(view.getByRole("button", { name: "Remove two.png" }));
    await idle();
    forgetHeldImages();
    expect(await loadImages(KEY)).toEqual([]);
  });

  it("an_image_pasted_while_the_draft_loads_joins_the_kept_ones", async () => {
    let view = renderChat();
    await settle();
    await paste(view, "kept.png");
    restart();

    view = renderChat();
    const file = new File([new Uint8Array([255, 216, 255])], "new.jpg", { type: "image/jpeg" });
    fireEvent.paste(box(view), { clipboardData: { files: [file], items: [], types: ["Files"], getData: () => "" } });
    await idle();
    await settle();
    view.getByRole("button", { name: "Remove kept.png" });
    view.getByRole("button", { name: "Remove new.jpg" });
    restart();

    view = renderChat();
    await idle();
    await settle();
    expect(view.getAllByRole("button", { name: /^Remove / }).map((b) => b.getAttribute("aria-label"))).toEqual([
      "Remove kept.png",
      "Remove new.jpg",
    ]);
  });

  it("a_returned_message_keeps_its_images_as_the_draft", async () => {
    returnDraft(KEY, {
      text: "Fix the login",
      images: [{ name: "Image", media_type: "image/png", data_base64: "iVBORw==" }],
      files: [],
      problem: "The agent could not start.",
    });
    let view = renderChat();
    view.getByRole("button", { name: "Remove Image" });
    await settle();
    view.getByText("The agent could not start.");
    await idle();
    takeReturned(KEY);
    restart();

    view = renderChat();
    expect(box(view).value).toBe("Fix the login");
    await idle();
    await settle();
    view.getByRole("button", { name: "Remove Image" });
  });
});

describe("files in a draft", () => {
  const PDF = String.raw`C:\Users\me\Downloads\slip (2).pdf`;
  const DOCS = String.raw`C:\work\docs`;
  const chipTitles = (view: ReturnType<typeof renderChat>) =>
    [...view.container.querySelectorAll(".composer-files .file-chip")].map((chip) => chip.getAttribute("title"));

  async function drop(view: ReturnType<typeof renderChat>, paths: string[]) {
    document.elementFromPoint = () => view.container.querySelector(".chat-scroll");
    host.drag!({ type: "drop", x: 10, y: 10, paths });
    await settle();
    await settle();
  }

  it("dropped_files_are_there_in_the_first_frame_after_switching_back", async () => {
    let view = renderChat();
    await settle();
    await drop(view, [PDF, DOCS]);
    expect(chipTitles(view)).toEqual([PDF, DOCS]);
    cleanup();

    view = renderChat();
    expect(chipTitles(view)).toEqual([PDF, DOCS]);
  });

  it("dropped_files_survive_a_restart_and_a_send_while_they_load_waits_for_them", async () => {
    let view = renderChat();
    await settle();
    await drop(view, [PDF, DOCS]);
    type(view, "Check these");
    await idle();
    restart();

    view = renderChat();
    expect(chipTitles(view)).toEqual([]);
    fireEvent.keyDown(box(view), { key: "Enter" });
    expect(sends(view)).toEqual([]);
    await idle();
    await settle();
    expect(sends(view)).toEqual([
      {
        thread_id: "chat-thread",
        text: `Check these\n\n@"${PDF}" @${DOCS}`,
        images: [],
        mentions: [PDF, DOCS],
        attachments: [{ path: PDF }, { path: DOCS, folder: true }],
      },
    ]);
    await idle();
    forgetHeldImages();
    expect(await loadFiles(KEY)).toEqual([]);
  });

  it("removing_a_chip_removes_it_from_the_kept_draft", async () => {
    let view = renderChat();
    await settle();
    await drop(view, [PDF, String.raw`C:\a.zip`]);
    fireEvent.click(view.getByRole("button", { name: "Remove slip (2).pdf" }));
    await idle();
    restart();

    view = renderChat();
    await idle();
    await settle();
    expect(chipTitles(view)).toEqual([String.raw`C:\a.zip`]);
  });

  it("a_send_that_fails_brings_its_chips_back", async () => {
    const view = renderChat();
    await settle();
    await drop(view, [PDF]);
    type(view, "Read it");
    view.conn.request = (() => Promise.reject(new RpcFailure("agent_missing", "Claude Code is not installed."))) as never;
    fireEvent.keyDown(box(view), { key: "Enter" });
    await settle();
    view.getByText("Claude Code is not installed.");
    expect(box(view).value).toBe("Read it");
    expect(chipTitles(view)).toEqual([PDF]);
  });

  it("a_failed_send_keeps_chips_added_after_it", async () => {
    let view = renderChat();
    await settle();
    await drop(view, [PDF]);
    type(view, "Read it");
    let refuse!: () => void;
    view.conn.request = (() =>
      new Promise((_, reject) => (refuse = () => reject(new RpcFailure("agent_missing", "Claude Code is not installed."))))) as never;
    fireEvent.keyDown(box(view), { key: "Enter" });
    await settle();
    await drop(view, [DOCS]);
    refuse();
    await settle();
    expect(box(view).value).toBe("Read it");
    expect(chipTitles(view)).toEqual([PDF, DOCS]);

    await idle();
    restart();
    view = renderChat();
    await idle();
    await settle();
    expect(chipTitles(view)).toEqual([PDF, DOCS]);
  });

  it("a_returned_first_message_brings_its_chips_back", async () => {
    returnDraft(KEY, {
      text: "Fix the login",
      images: [],
      files: [{ path: "src/login.rs" }],
      problem: "The agent could not start.",
    });
    let view = renderChat();
    expect(chipTitles(view)).toEqual(["src/login.rs"]);
    await idle();
    takeReturned(KEY);
    restart();

    view = renderChat();
    expect(box(view).value).toBe("Fix the login");
    await idle();
    await settle();
    expect(chipTitles(view)).toEqual(["src/login.rs"]);
  });
});
