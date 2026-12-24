import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { afterEach, beforeAll, describe, expect, it, onTestFinished, vi } from "vitest";
import { StartPage, type Start } from "../flows/StartPage";
import type { DroppedFile, DroppedImage, FileDrag } from "../shell/host";
import { fullPath, middleTruncate, typedText, withAttachments } from "./attachments";
import { forgetHeldImages } from "./draftImages";
import { pickRequest } from "../picker/request";
import { dropMention, isImagePath } from "./fileDrop";
import { mentionText } from "./pickers/MentionPicker";
import { renderChat, settle, stubLayout } from "./testing";

const host = vi.hoisted(() => ({
  drag: undefined as undefined | ((drag: FileDrag) => void),
  reads: [] as { path: string; maxBytes: number }[],
  described: [] as string[],
  files: {} as Record<string, DroppedImage | Error>,
  kinds: {} as Record<string, DroppedFile | Error>,
}));
vi.mock("../shell/host", () => ({
  detectHost: () => ({
    onFileDrag(handler: (drag: FileDrag) => void) {
      host.drag = handler;
      return () => {};
    },
    async readDroppedImage(path: string, maxBytes: number) {
      host.reads.push({ path, maxBytes });
      const file = host.files[path];
      if (file instanceof Error) throw file;
      return file ?? { kind: "unsupported" };
    },
    async describeDropped(path: string) {
      host.described.push(path);
      const kind = host.kinds[path];
      if (kind instanceof Error) throw kind;
      return kind ?? { kind: "file" };
    },
  }),
}));

/** What the pointer is over when the shell reports a point; jsdom has no layout to find it. */
let under: Element | null = null;

beforeAll(() => {
  stubLayout();
  document.elementFromPoint = () => under;
});
afterEach(() => {
  cleanup();
  localStorage.clear();
  forgetHeldImages();
  host.reads = [];
  host.described = [];
  host.files = {};
  host.kinds = {};
  pickRequest()?.answer([]);
  under = null;
  vi.restoreAllMocks();
});

const WORKDIR = String.raw`D:\Repos\Apps\Feresa`;
const PNG: DroppedImage = { kind: "image", media_type: "image/png", data_base64: "iVBORw==" };
const JPEG: DroppedImage = { kind: "image", media_type: "image/jpeg", data_base64: "/9j/4A==" };
const FOLDER: DroppedFile = { kind: "folder" };
/** The composer's cap for one message's images, in file bytes. */
const MAX_BYTES = 24_330_240;

const sends = (view: ReturnType<typeof renderChat>) =>
  view.conn.calls.filter((c) => c.method === "thread.send").map((c) => c.params);
it("a_file_dropped_on_an_agents_tab_does_not_go_into_the_chat_under_it", async () => {
  const view = renderChat({ agent: () => "a", items: [{ id: "a", at_ms: 0, body: { type: "subagent", label: "Map it", prompt: "Map", status: "running" } }] });
  await settle();
  under = view.container.querySelector(".agent-view");
  expect(under).not.toBeNull();
  host.drag!({ type: "drop", x: 1, y: 1, paths: [String.raw`D:\a.txt`] });
  await settle();
  expect(host.described).toEqual([]);
});

const box = (view: { getByRole: ReturnType<typeof render>["getByRole"] }) =>
  view.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement;
const messages = (view: ReturnType<typeof renderChat>) => view.container.querySelector(".chat-scroll")!;
const chips = (view: { container: HTMLElement }) => [...view.container.querySelectorAll<HTMLElement>(".composer-files .file-chip")];

async function drop(paths: string[], over: Element | null) {
  under = over;
  host.drag!({ type: "over", x: 10, y: 10 });
  host.drag!({ type: "drop", x: 10, y: 10, paths });
  await settle();
  await settle();
}

function type(view: ReturnType<typeof renderChat>, value: string, caret = value.length) {
  const input = box(view);
  input.value = value;
  fireEvent.input(input);
  input.setSelectionRange(caret, caret);
}

describe("dropping files from outside the window", () => {
  it("files_and_folders_become_chips_and_go_as_references_after_the_text", async () => {
    const view = renderChat({ workdir: WORKDIR });
    await settle();
    type(view, "Look at these", 8);
    host.kinds = { [String.raw`D:\Repos\Apps\Feresa\docs`]: FOLDER };
    const notes = String.raw`C:\Users\me\My Notes\plan.txt`;
    await drop(
      [String.raw`D:\Repos\Apps\Feresa\src\main.rs`, String.raw`D:\Repos\Apps\Feresa\docs`, notes, String.raw`C:\tmp\log.txt`],
      messages(view),
    );
    expect(box(view).value).toBe("Look at these");
    expect(chips(view).map((chip) => chip.getAttribute("title"))).toEqual([
      String.raw`D:\Repos\Apps\Feresa\src\main.rs`,
      String.raw`D:\Repos\Apps\Feresa\docs`,
      notes,
      String.raw`C:\tmp\log.txt`,
    ]);
    expect(chips(view).map((chip) => chip.querySelector(".file-chip-kind")!.textContent)).toEqual(["RS", "Folder", "TXT", "TXT"]);
    view.getByRole("button", { name: "Remove plan.txt" });
    expect(host.reads).toEqual([]);

    fireEvent.keyDown(box(view), { key: "Enter" });
    await settle();
    expect(sends(view)).toEqual([
      {
        thread_id: "chat-thread",
        text: `Look at these\n\n@src/main.rs @docs @"${notes}" @C:\\tmp\\log.txt`,
        images: [],
        mentions: ["src/main.rs", "docs", notes, String.raw`C:\tmp\log.txt`],
        attachments: [{ path: "src/main.rs" }, { path: "docs", folder: true }, { path: notes }, { path: String.raw`C:\tmp\log.txt` }],
      },
    ]);
    expect(chips(view)).toEqual([]);
  });

  it("only_the_images_claude_takes_attach_as_pictures_and_every_other_file_is_a_chip", async () => {
    const view = renderChat({ workdir: WORKDIR });
    await settle();
    host.files = { [String.raw`C:\shots\one.PNG`]: PNG, [String.raw`C:\shots\two.jpg`]: JPEG };
    await drop(
      [
        String.raw`C:\shots\one.PNG`,
        String.raw`C:\Downloads\slip_710903105759 (2).pdf`,
        String.raw`C:\clips\talk.mkv`,
        String.raw`C:\music\song.flac`,
        String.raw`C:\shots\two.jpg`,
        String.raw`C:\Downloads\logs.7z`,
        String.raw`C:\Downloads\budget.xlsx`,
        String.raw`C:\shots\photo.heic`,
        String.raw`C:\notes\todo.md`,
        String.raw`C:\bin\tool.exe`,
      ],
      messages(view),
    );
    expect(host.reads.map((read) => read.path)).toEqual([String.raw`C:\shots\one.PNG`, String.raw`C:\shots\two.jpg`]);
    view.getByRole("button", { name: "Remove one.PNG" });
    view.getByRole("button", { name: "Remove two.jpg" });
    expect(chips(view).map((chip) => chip.dataset.kind)).toEqual([
      "pdf",
      "video",
      "audio",
      "archive",
      "sheet",
      "image",
      "text",
      "file",
    ]);
    expect(box(view).value).toBe("");
  });

  it("an_svg_or_bmp_chip_shows_a_small_picture_of_it", async () => {
    // jsdom draws nothing: the picture decodes and the canvas hands back a fixed PNG.
    Object.defineProperty(HTMLImageElement.prototype, "decode", { configurable: true, value: async () => {} });
    onTestFinished(() => void delete (HTMLImageElement.prototype as { decode?: unknown }).decode);
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({ drawImage() {} } as never);
    vi.spyOn(HTMLCanvasElement.prototype, "toDataURL").mockReturnValue("data:image/png;base64,dGh1bWI=");
    const view = renderChat();
    await settle();
    host.kinds = { [String.raw`C:\art\logo.svg`]: { kind: "file", preview: { media_type: "image/svg+xml", data_base64: "PHN2Zz4=" } } };
    await drop([String.raw`C:\art\logo.svg`, String.raw`C:\art\photo.tiff`], messages(view));
    const [svg, tiff] = chips(view);
    expect(svg!.querySelector("img")!.getAttribute("src")).toBe("data:image/png;base64,dGh1bWI=");
    expect(tiff!.querySelector("img")).toBeNull();
    expect(tiff!.dataset.kind).toBe("image");
  });

  it("a_file_that_cannot_be_read_is_left_out_with_why_and_a_second_drop_of_a_file_is_ignored", async () => {
    const view = renderChat();
    await settle();
    host.kinds = { [String.raw`C:\gone.pdf`]: new Error("gone.pdf could not be read: not found") };
    await drop([String.raw`C:\gone.pdf`, String.raw`C:\a.pdf`], messages(view));
    view.getByText("gone.pdf could not be read: not found");
    await drop([String.raw`C:\a.pdf`], messages(view));
    expect(chips(view).map((chip) => chip.getAttribute("title"))).toEqual([String.raw`C:\a.pdf`]);
  });

  it("removing_a_chip_takes_it_out_of_the_message", async () => {
    const view = renderChat();
    await settle();
    await drop([String.raw`C:\a.pdf`, String.raw`C:\b.zip`], messages(view));
    fireEvent.click(view.getByRole("button", { name: "Remove a.pdf" }));
    fireEvent.keyDown(box(view), { key: "Enter" });
    await settle();
    expect(sends(view)).toEqual([
      {
        thread_id: "chat-thread",
        text: String.raw`@C:\b.zip`,
        images: [],
        mentions: [String.raw`C:\b.zip`],
        attachments: [{ path: String.raw`C:\b.zip` }],
      },
    ]);
  });

  it("dropped_images_are_attached_like_pasted_ones", async () => {
    const view = renderChat({ workdir: WORKDIR });
    await settle();
    host.files = { [String.raw`C:\shots\one.PNG`]: PNG, [String.raw`C:\shots\two.jpg`]: JPEG };
    await drop([String.raw`C:\shots\one.PNG`, String.raw`C:\shots\two.jpg`], messages(view));
    view.getByRole("button", { name: "Remove one.PNG" });
    view.getByRole("button", { name: "Remove two.jpg" });
    expect(box(view).value).toBe("");
    // Each read is held to what is left of the message's room.
    expect(host.reads).toEqual([
      { path: String.raw`C:\shots\one.PNG`, maxBytes: MAX_BYTES },
      { path: String.raw`C:\shots\two.jpg`, maxBytes: MAX_BYTES - 6 },
    ]);

    fireEvent.keyDown(box(view), { key: "Enter" });
    await settle();
    expect(sends(view)).toEqual([
      {
        thread_id: "chat-thread",
        text: "",
        images: [
          { media_type: "image/png", data_base64: "iVBORw==" },
          { media_type: "image/jpeg", data_base64: "/9j/4A==" },
        ],
        mentions: [],
      },
    ]);
  });

  it("a_mixed_drop_attaches_the_images_and_chips_the_rest", async () => {
    const view = renderChat({ workdir: WORKDIR });
    await settle();
    host.files = { [String.raw`D:\Repos\Apps\Feresa\shot.webp`]: PNG };
    await drop([String.raw`D:\Repos\Apps\Feresa\shot.webp`, String.raw`D:\Repos\Apps\Feresa\notes.md`], messages(view));
    view.getByRole("button", { name: "Remove shot.webp" });
    view.getByRole("button", { name: "Remove notes.md" });
    expect(box(view).value).toBe("");
  });

  it("images_the_composer_cannot_send_are_refused_with_the_paste_messages", async () => {
    const view = renderChat();
    await settle();
    host.files = { [String.raw`C:\huge.png`]: { kind: "too_large" }, [String.raw`C:\fake.gif`]: { kind: "unsupported" } };
    await drop([String.raw`C:\huge.png`], messages(view));
    view.getByText("That image is too large to send: the images in one message must stay under 24 MB in all.");
    await drop([String.raw`C:\fake.gif`], messages(view));
    view.getByText("Feresa can send PNG, JPEG, GIF and WebP images, and fake.gif is none of them.");
    host.files[String.raw`C:\gone.png`] = new Error("gone.png could not be read: not found");
    await drop([String.raw`C:\gone.png`], messages(view));
    view.getByText("gone.png could not be read: not found");
    expect(view.queryAllByRole("button", { name: /^Remove / })).toEqual([]);
  });

  it("a_drop_outside_the_chat_view_does_nothing", async () => {
    const view = renderChat({ workdir: WORKDIR });
    await settle();
    const sidebar = document.body.appendChild(document.createElement("nav"));
    host.files = { [String.raw`C:\shot.png`]: PNG };
    await drop([String.raw`C:\shot.png`, String.raw`D:\Repos\Apps\Feresa\a.rs`], sidebar);
    await drop([String.raw`C:\shot.png`], null);
    expect(box(view).value).toBe("");
    expect(host.reads).toEqual([]);
    expect(host.described).toEqual([]);
    sidebar.remove();
  });

  it("dragging_over_the_chat_view_shows_the_drop_state", async () => {
    const view = renderChat();
    await settle();
    const composer = view.container.querySelector(".composer")!;
    const outside = document.body.appendChild(document.createElement("aside"));
    const shown = () => composer.hasAttribute("data-dropping") && view.queryByText("Drop to add to your message") !== null;

    under = messages(view);
    host.drag!({ type: "over", x: 5, y: 5 });
    expect(shown()).toBe(true);
    under = outside;
    host.drag!({ type: "over", x: 900, y: 5 });
    expect(shown()).toBe(false);
    under = composer;
    host.drag!({ type: "over", x: 5, y: 700 });
    expect(shown()).toBe(true);
    host.drag!({ type: "leave" });
    expect(shown()).toBe(false);
    host.drag!({ type: "over", x: 5, y: 5 });
    host.drag!({ type: "drop", x: 5, y: 5, paths: [] });
    expect(shown()).toBe(false);
    outside.remove();
  });

  it("the_start_page_takes_drops_from_the_project_folder", async () => {
    const started: Start[] = [];
    const view = render(() => (
      <StartPage
        project={{ id: "feresa", name: "Feresa", path: WORKDIR, is_git: true, position: 0, collapsed: false, created_ms: 0 }}
        onStart={async (start) => void started.push(start)}
        onLeave={() => {}}
      />
    ));
    await drop([String.raw`D:\Repos\Apps\Feresa\README.md`], view.container.querySelector(".start-head")!);
    expect(box(view).value).toBe("");
    view.getByRole("button", { name: "Remove README.md" });
    fireEvent.keyDown(box(view), { key: "Enter" });
    await settle();
    expect(started.map(({ text, mentions, attachments }) => ({ text, mentions, attachments }))).toEqual([
      { text: "@README.md", mentions: ["README.md"], attachments: [{ path: "README.md" }] },
    ]);
  });
});

describe("the attach button", () => {
  it("picks_any_file_and_adds_it_as_a_drop_would", async () => {
    const view = renderChat({ workdir: WORKDIR });
    await settle();
    host.files = { [String.raw`C:\shots\one.png`]: PNG };
    fireEvent.click(view.getByRole("button", { name: "Attach" }));
    expect(pickRequest()?.kind).toBe("files");
    pickRequest()!.answer([String.raw`C:\Downloads\slip.pdf`, String.raw`C:\shots\one.png`]);
    await settle();
    await settle();
    expect(pickRequest()).toBeUndefined();
    view.getByRole("button", { name: "Remove slip.pdf" });
    view.getByRole("button", { name: "Remove one.png" });
  });
});

describe("what a drop becomes", () => {
  it("only_the_four_image_kinds_attach", () => {
    expect(["a.png", "b.JPG", "c.jpeg", "d.gif", "e.webp"].every(isImagePath)).toBe(true);
    expect(["f.bmp", "g.svg", "h.png.txt", "png", String.raw`C:\shots`].some(isImagePath)).toBe(false);
  });

  it("a_path_inside_the_session_folder_is_relative_and_others_are_whole", () => {
    expect(dropMention(String.raw`D:\Repos\Apps\Feresa\src\lib.rs`, WORKDIR)).toBe("src/lib.rs");
    expect(dropMention(String.raw`d:\repos\apps\feresa\src`, WORKDIR)).toBe("src");
    expect(dropMention(String.raw`D:\Repos\Apps\FeresaOld\x.rs`, WORKDIR)).toBe(String.raw`D:\Repos\Apps\FeresaOld\x.rs`);
    expect(dropMention(WORKDIR, WORKDIR)).toBe(WORKDIR);
    expect(dropMention(String.raw`C:\x.rs`, undefined)).toBe(String.raw`C:\x.rs`);
  });

  it("a_path_with_a_space_is_quoted", () => {
    expect(mentionText("src/main.rs")).toBe("src/main.rs");
    expect(mentionText(String.raw`C:\My Files\a.txt`)).toBe(String.raw`"C:\My Files\a.txt"`);
  });

  it("the_references_follow_the_text_and_come_off_again", () => {
    const files = [{ path: String.raw`C:\My Files\a.pdf` }, { path: "docs", folder: true }];
    const sent = withAttachments("Read these", files);
    expect(sent).toBe(String.raw`Read these` + `\n\n` + String.raw`@"C:\My Files\a.pdf" @docs`);
    expect(typedText(sent, files)).toBe("Read these");
    expect(withAttachments("", files)).toBe(String.raw`@"C:\My Files\a.pdf" @docs`);
    expect(typedText(String.raw`@"C:\My Files\a.pdf" @docs`, files)).toBe("");
    expect(withAttachments("Plain", [])).toBe("Plain");
    expect(typedText("Something else", files)).toBe("Something else");
  });

  it("a_long_name_is_cut_in_the_middle_and_a_sent_path_is_made_whole_for_its_tooltip", () => {
    expect(middleTruncate("slip_710903105759 (2).pdf")).toBe("slip_710903105759 (2).pdf");
    const cut = middleTruncate("quarterly_report_final_version_reviewed_by_finance.pdf");
    expect(cut).toHaveLength(26);
    expect(cut).toBe("quarterly_report_…ance.pdf");
    expect(fullPath("src/main.rs", WORKDIR)).toBe(String.raw`D:\Repos\Apps\Feresa\src\main.rs`);
    expect(fullPath(String.raw`C:\tmp\a.txt`, WORKDIR)).toBe(String.raw`C:\tmp\a.txt`);
    expect(fullPath("src/main.rs", undefined)).toBe("src/main.rs");
  });
});
