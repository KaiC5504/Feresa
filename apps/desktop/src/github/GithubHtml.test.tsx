import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ViewerOptions } from "../chat/ImageViewer";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import type { ImageInput } from "../protocol/ImageInput";
import { GithubHtml, imageKey } from "./GithubHtml";
import { sanitizeGithubHtml } from "./html";

const host = vi.hoisted(() => ({ current: undefined as undefined | { openExternal: (url: string) => Promise<void> } }));
vi.mock("../shell/host", () => ({ detectHost: () => host.current }));
const viewer = vi.hoisted(() => ({ opened: [] as ViewerOptions[] }));
vi.mock("../chat/ImageViewer", () => ({
  openImageViewer: async (options: ViewerOptions) => void viewer.opened.push(options),
}));

afterEach(() => {
  cleanup();
  host.current = undefined;
  viewer.opened = [];
});

const SHOT = "https://private-user-images.githubusercontent.com/1/shot.png";
const PAGE: ImageInput = { media_type: "image/jpeg", data_base64: "/9j/4AAQ" };

function renderHtml(html: string, images: Record<string, ImageInput> = {}, fullImages: Record<string, ImageInput> = {}) {
  const conn = createFakeConnection({
    projects: [],
    sessions: [],
    threads: [],
    snapshots: {},
    images: { [SHOT]: { media_type: "image/png", data_base64: "iVBORw0KGgo=" }, ...images },
    fullImages,
  });
  const view = render(() => (
    <ConnectionContext.Provider value={conn}>
      <GithubHtml html={html} projectId="feresa" />
    </ConnectionContext.Provider>
  ));
  return { conn, view };
}

describe("GitHub's HTML", () => {
  it("github_html_strips_scripts_and_handlers", () => {
    const out = sanitizeGithubHtml(
      `<p onclick="alert(1)" style="color:red" id="x">Hi <a href="javascript:alert(2)">bad</a> <a href="https://github.com/o/r" onmouseover="alert(3)">ok</a></p>` +
        `<script>alert(4)</script><img src="x" onerror="alert(5)"><iframe src="https://evil.example"></iframe>` +
        `<form action="https://evil.example"><button>Send</button></form><svg onload="alert(6)"><circle /></svg>`,
    );
    expect(out).not.toMatch(/script|onclick|onerror|onmouseover|onload|javascript:|iframe|<form|<button|<svg|style=|id=/i);
    const box = document.createElement("div");
    box.innerHTML = out;
    expect(box.textContent).toContain("Hi");
    const links = [...box.querySelectorAll("a")];
    expect(links.find((a) => a.textContent === "ok")?.getAttribute("href")).toBe("https://github.com/o/r");
    expect(links.find((a) => a.textContent === "bad")?.hasAttribute("href") ?? false).toBe(false);
  });

  it("task_lists_are_read_only_boxes_and_clipboard_buttons_go", () => {
    const out = sanitizeGithubHtml(
      `<ul class="contains-task-list"><li class="task-list-item"><input type="checkbox" class="task-list-item-checkbox" checked disabled> Reproduce it</li>` +
        `<li class="task-list-item"><input type="checkbox" class="task-list-item-checkbox" disabled> Fix it</li></ul>` +
        `<div class="highlight highlight-source-rust"><pre><span class="pl-k">let</span> x = 1;</pre><div class="zeroclipboard-container"><clipboard-copy>Copy</clipboard-copy></div></div>`,
    );
    const box = document.createElement("div");
    box.innerHTML = out;
    expect(box.querySelector("input")).toBeNull();
    const boxes = [...box.querySelectorAll('[role="checkbox"]')];
    expect(boxes.map((b) => b.getAttribute("aria-checked"))).toEqual(["true", "false"]);
    expect(boxes.every((b) => b.getAttribute("aria-disabled") === "true")).toBe(true);
    expect(box.querySelector(".zeroclipboard-container")).toBeNull();
    expect(box.querySelector(".pl-k")?.textContent).toBe("let");
  });

  it("images_from_other_hosts_stay_links", () => {
    const out = sanitizeGithubHtml(
      `<p><img src="https://evil.example/cat.png" alt="cat"> and <img src="${SHOT}" alt="shot" srcset="https://evil.example/2x.png 2x"></p>` +
        `<p><a href="https://evil.example/big.png"><img src="https://evil.example/big.png" alt="big"></a></p>`,
    );
    const box = document.createElement("div");
    box.innerHTML = out;
    const imgs = [...box.querySelectorAll("img")];
    expect(imgs).toHaveLength(1);
    // Nothing loads until the core has fetched it.
    expect(imgs[0]!.hasAttribute("src")).toBe(false);
    expect(imgs[0]!.hasAttribute("srcset")).toBe(false);
    expect(imgs[0]!.getAttribute("data-gh-src")).toBe(SHOT);
    const cat = [...box.querySelectorAll("a")].find((a) => a.textContent === "cat");
    expect(cat?.getAttribute("href")).toBe("https://evil.example/cat.png");
    // Already inside a link, the image becomes that link's words rather than a second link.
    const big = [...box.querySelectorAll("a")].find((a) => a.textContent === "big");
    expect(big?.getAttribute("href")).toBe("https://evil.example/big.png");
    expect(big?.querySelector("a")).toBeNull();
  });

  it("an_attribute_cannot_ask_for_an_image_from_elsewhere", () => {
    const out = sanitizeGithubHtml(`<img data-gh-src="https://evil.example/x.png" alt="x"><span data-gh-src="https://evil.example/y.png">y</span>`);
    expect(out).not.toContain("evil.example/y.png");
    const box = document.createElement("div");
    box.innerHTML = out;
    expect(box.querySelector("[data-gh-src]")).toBeNull();
  });

  it("github_images_load_through_the_core", async () => {
    const { conn, view } = renderHtml(`<p>See <img src="${SHOT}" alt="shot"></p>`);
    const img = view.container.querySelector("img")!;
    await waitFor(() => expect(img.getAttribute("src")).toBe("data:image/png;base64,iVBORw0KGgo="));
    expect(conn.calls.filter((c) => c.method === "github.image")).toEqual([{ method: "github.image", params: { url: SHOT } }]);
  });

  it("a_signed_image_is_fetched_once_whatever_its_jwt", async () => {
    const signed = "https://private-user-images.githubusercontent.com/1/again.png";
    const [one, two] = [`${signed}?jwt=one`, `${signed}?jwt=two`];
    const { conn, view } = renderHtml(`<p><img src="${one}" alt="a"></p><p><img src="${two}" alt="b"></p>`, { [one]: PAGE, [two]: PAGE });
    const imgs = [...view.container.querySelectorAll("img")];
    await waitFor(() => expect(imgs.map((img) => img.getAttribute("src"))).toEqual(["data:image/jpeg;base64,/9j/4AAQ", "data:image/jpeg;base64,/9j/4AAQ"]));
    expect(conn.calls.filter((c) => c.method === "github.image")).toEqual([{ method: "github.image", params: { url: one } }]);
    expect(imageKey(one)).toBe("private-user-images.githubusercontent.com/1/again.png");
    // Elsewhere the query can name another picture.
    expect(imageKey("https://camo.githubusercontent.com/a?v=1")).not.toBe(imageKey("https://camo.githubusercontent.com/a?v=2"));
  });

  it("a_tall_image_is_capped_from_its_attributes_before_it_loads", async () => {
    const tall = "https://private-user-images.githubusercontent.com/1/tall.png";
    const plain = "https://user-images.githubusercontent.com/1/plain.png";
    const { view } = renderHtml(`<p><img src="${tall}" width="645" height="1398" alt="tall"> <img src="${plain}" width="50%" alt="plain"></p>`, {
      [tall]: PAGE,
      [plain]: PAGE,
    });
    const [sized, unsized] = [...view.container.querySelectorAll("img")];
    // The ratio github.css narrows it by is there before the image is, with a blank of its size.
    expect(Number(sized!.style.getPropertyValue("--gh-ratio"))).toBeCloseTo(645 / 1398);
    expect(sized!.getAttribute("width")).toBe("645");
    expect(sized!.hasAttribute("data-gh-loading")).toBe(true);
    expect(decodeURIComponent(sized!.getAttribute("src")!)).toBe(
      'data:image/svg+xml,<svg xmlns="http://www.w3.org/2000/svg" width="645" height="1398"/>',
    );
    await waitFor(() => expect(sized!.getAttribute("src")).toBe("data:image/jpeg;base64,/9j/4AAQ"));
    expect(sized!.hasAttribute("data-gh-loading")).toBe(false);
    // Without both sizes it has to load first.
    expect(unsized!.style.getPropertyValue("--gh-ratio")).toBe("");
    await waitFor(() => expect(unsized!.hasAttribute("src")).toBe(true));
    Object.defineProperties(unsized, { naturalWidth: { value: 1600 }, naturalHeight: { value: 800 } });
    fireEvent.load(unsized!);
    expect(unsized!.style.getPropertyValue("--gh-ratio")).toBe("2");
  });

  it("clicking_an_image_opens_it_full_size_in_the_viewer", async () => {
    const opened: string[] = [];
    host.current = { openExternal: async (url) => void opened.push(url) };
    const shot = "https://private-user-images.githubusercontent.com/1/click.png?jwt=x";
    const { conn, view } = renderHtml(
      `<p><a href="https://github.com/user-attachments/assets/1"><img src="${shot}" width="645" height="1398" alt="shot"></a> <a href="https://github.com/o/r">repo</a></p>`,
      { [shot]: PAGE },
      { [shot]: { media_type: "image/png", data_base64: "FULL" } },
    );
    const img = view.container.querySelector("img")!;
    // Still loading, it opens nothing, not even its link.
    expect(fireEvent.click(img)).toBe(false);
    await waitFor(() => expect(img.getAttribute("src")).toBe("data:image/jpeg;base64,/9j/4AAQ"));
    expect(viewer.opened).toEqual([]);

    expect(fireEvent.click(img)).toBe(false);
    await waitFor(() => expect(viewer.opened).toHaveLength(1));
    expect(viewer.opened[0]!.sources).toEqual(["data:image/png;base64,FULL"]);
    expect(viewer.opened[0]!.thumb(0)).toBe(img);
    expect(conn.calls.filter((c) => c.method === "github.image").at(-1)).toEqual({ method: "github.image", params: { url: shot, full: true } });

    // Enter on the link around it clicks the link, and opens the viewer too.
    fireEvent.click(img.closest("a")!);
    await waitFor(() => expect(viewer.opened).toHaveLength(2));
    expect(opened).toEqual([]);
    fireEvent.click(view.container.querySelector('a[href="https://github.com/o/r"]')!);
    expect(opened).toEqual(["https://github.com/o/r"]);
  });

  it("an_image_the_core_refuses_becomes_a_link", async () => {
    const other = "https://user-images.githubusercontent.com/2/missing.png";
    const { view } = renderHtml(`<p><img src="${other}" alt="missing"></p>`);
    await waitFor(() => expect(view.container.querySelector("img")).toBeNull());
    expect(view.container.querySelector("a")?.getAttribute("href")).toBe(other);
  });

  it("links_open_outside_through_openLink", () => {
    const opened: string[] = [];
    host.current = { openExternal: async (url) => void opened.push(url) };
    const { view } = renderHtml(`<p><a href="https://github.com/o/r/issues/3">#3</a> <a href="/o/r/pull/4">#4</a></p>`);
    for (const a of view.container.querySelectorAll("a")) expect(fireEvent.click(a)).toBe(false);
    expect(opened).toEqual(["https://github.com/o/r/issues/3", "https://github.com/o/r/pull/4"]);
  });
});
