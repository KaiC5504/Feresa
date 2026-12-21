import { cleanup, fireEvent } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { GH_OWNER, githubFixtures } from "../dev/githubFixtures";
import { callsOf, renderPage, settle } from "./testing";

beforeEach(() => localStorage.clear());
afterEach(() => cleanup());

const OWNER_PICTURE = "https://avatars.githubusercontent.com/u/1?s=64&v=4";
const BOT_PICTURE = "https://avatars.githubusercontent.com/u/2?s=64&v=4";

function seedWithPictures() {
  const seed = structuredClone(githubFixtures);
  const issue = seed.github.issues![58]!;
  issue.summary.avatar_url = OWNER_PICTURE;
  for (const entry of issue.timeline) {
    if (entry.type === "event") entry.avatar_url = OWNER_PICTURE;
    if (entry.type === "comment") entry.avatar_url = entry.author === GH_OWNER ? OWNER_PICTURE : BOT_PICTURE;
  }
  seed.github.meta = { ...seed.github.meta!, viewer_avatar_url: OWNER_PICTURE };
  // Only the owner's picture comes; the bot's is refused, as a failed fetch would be.
  return { ...seed, images: { [OWNER_PICTURE]: { media_type: "image/png", data_base64: "iVBORw0KGgo=" } } };
}

describe("avatars", () => {
  it("a_picture_shows_over_the_initial_and_is_fetched_once_per_person", async () => {
    const page = renderPage({ seed: seedWithPictures(), view: { open: { kind: "issue", number: 58 } } });
    const body = await page.findByRole("article", { name: "KaiC5504 opened this" });
    await settle();

    const avatar = body.querySelector(".gh-avatar")!;
    expect(avatar.textContent).toBe("K");
    expect(avatar.querySelector("img")?.getAttribute("src")).toBe("data:image/png;base64,iVBORw0KGgo=");
    expect(page.container.querySelector(".gh-reply .gh-avatar img")).not.toBeNull();
    expect(page.container.querySelectorAll(".gh-event .gh-avatar-small img")).toHaveLength(2);
    // The owner is in the body, a comment, two events and the comment box: one fetch.
    expect(callsOf(page.conn, "github.image")).toEqual([{ url: OWNER_PICTURE }, { url: BOT_PICTURE }]);
  });

  it("the_initial_stays_when_the_picture_fails_or_will_not_draw", async () => {
    const page = renderPage({ seed: seedWithPictures(), view: { open: { kind: "issue", number: 58 } } });
    const bot = await page.findByRole("article", { name: "reviewer-bot commented" });
    await settle();
    const botAvatar = bot.querySelector(".gh-avatar")!;
    expect(botAvatar.textContent).toBe("R");
    expect(botAvatar.querySelector("img")).toBeNull();

    const owner = page.getByRole("article", { name: "KaiC5504 opened this" }).querySelector(".gh-avatar")!;
    fireEvent.error(owner.querySelector("img")!);
    expect(owner.querySelector("img")).toBeNull();
    expect(owner.textContent).toBe("K");
  });

  it("someone_without_a_picture_keeps_the_initial", async () => {
    const page = renderPage({ view: { open: { kind: "issue", number: 58 } } });
    const body = await page.findByRole("article", { name: "KaiC5504 opened this" });
    await settle();
    expect(body.querySelector(".gh-avatar")!.textContent).toBe("K");
    expect(page.container.querySelector(".gh-avatar img")).toBeNull();
    expect(callsOf(page.conn, "github.image")).toEqual([]);
  });
});
