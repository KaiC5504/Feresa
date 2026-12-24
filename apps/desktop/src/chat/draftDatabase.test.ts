import "fake-indexeddb/auto";
import { beforeEach, describe, expect, it, vi } from "vitest";

const DATABASE = "feresa-drafts";

/** The module afresh, as a new window loads it, with no database opened yet. */
const fresh = async () => {
  vi.resetModules();
  return import("./draftImages");
};

const open = (version: number) =>
  new Promise<{ db?: IDBDatabase; blocked: boolean }>((resolve) => {
    const request = indexedDB.open(DATABASE, version);
    let blocked = false;
    request.onblocked = () => {
      blocked = true;
    };
    request.onsuccess = () => resolve({ db: request.result, blocked });
    request.onerror = () => resolve({ blocked });
  });

/** An older window's version 1, holding `images` under `key`, left open. */
const olderWindowWith = (key: string, images: unknown[]) =>
  new Promise<IDBDatabase>((resolve) => {
    const request = indexedDB.open(DATABASE, 1);
    request.onupgradeneeded = () => request.result.createObjectStore("images").put(images, key);
    request.onsuccess = () => {
      request.result.onversionchange = () => {};
      resolve(request.result);
    };
  });

const image = (name: string) => ({ name, media_type: "image/png", data_base64: btoa(name) });
/** Waits until the blocked open has gone through, so that what the older window kept under `key` is found. */
const unblocked = (drafts: Awaited<ReturnType<typeof fresh>>, key: string) =>
  vi.waitFor(async () => expect(await drafts.loadImages(key)).toEqual([image("kept")]), { timeout: 3000 });

const within = <T>(ms: number, work: Promise<T>) =>
  Promise.race([work, new Promise<"hung">((resolve) => setTimeout(() => resolve("hung"), ms))]);

beforeEach(
  () =>
    new Promise<void>((resolve) => {
      const request = indexedDB.deleteDatabase(DATABASE);
      request.onsuccess = () => resolve();
      request.onerror = () => resolve();
    }),
);

describe("the drafts database", () => {
  it("a_blocked_open_falls_back_to_the_windows_copy", async () => {
    // An older window holds version 1 open and never lets go.
    const old = await olderWindowWith("older", [image("kept")]);
    const drafts = await fresh();

    expect(await within(3000, drafts.loadImages("chat:t1"))).toEqual([]);
    drafts.keepFiles("chat:t1", [{ path: "src/a.rs" }]);
    expect(await within(3000, drafts.loadFiles("chat:t1"))).toEqual([{ path: "src/a.rs" }]);
    old.close();
    // Letting go saves what was kept; it must begin before the next test deletes the database.
    await unblocked(drafts, "older");
  });

  it("saves_again_once_a_blocked_open_goes_through", async () => {
    const old = await olderWindowWith("older", [image("kept")]);
    const drafts = await fresh();
    expect(await within(3000, drafts.loadImages("chat:t1"))).toEqual([]);
    // The older window lets go, and the open that was given up on succeeds late.
    old.close();
    await unblocked(drafts, "older");

    drafts.keepFiles("chat:t1", [{ path: "src/a.rs" }]);
    drafts.forgetHeldImages();
    expect(await within(3000, drafts.loadFiles("chat:t1"))).toEqual([{ path: "src/a.rs" }]);
  });

  it("a_draft_read_during_a_block_is_read_again_once_it_goes_through", async () => {
    const old = await olderWindowWith("chat:t1", [image("kept")]);
    const drafts = await fresh();
    expect(await within(3000, drafts.loadImages("chat:t1"))).toEqual([]);
    old.close();
    await unblocked(drafts, "chat:t1");

    // As the composer does: what it finds, and the image pasted after it.
    const found = await within(3000, drafts.loadImages("chat:t1"));
    drafts.keepImages("chat:t1", [...(found === "hung" ? [] : found), image("new")]);
    drafts.forgetHeldImages();
    expect(await within(3000, drafts.loadImages("chat:t1"))).toEqual([image("kept"), image("new")]);
  });

  it("lists_kept_during_a_block_are_saved_once_it_goes_through_beside_the_stored_ones", async () => {
    const old = await olderWindowWith("chat:t1", [image("kept")]);
    const drafts = await fresh();
    expect(await within(3000, drafts.loadImages("chat:t1"))).toEqual([]);
    drafts.keepImages("chat:t1", [image("new")]);
    drafts.keepFiles("chat:t2", [{ path: "src/a.rs" }]);
    old.close();

    await vi.waitFor(() => expect(drafts.heldImages("chat:t1")).toEqual([image("kept"), image("new")]), { timeout: 3000 });
    drafts.forgetHeldImages();
    expect(await within(3000, drafts.loadImages("chat:t1"))).toEqual([image("kept"), image("new")]);
    expect(await within(3000, drafts.loadFiles("chat:t2"))).toEqual([{ path: "src/a.rs" }]);
  });

  it("closes_when_a_newer_window_upgrades_the_database", async () => {
    const drafts = await fresh();
    expect(await drafts.loadImages("chat:t1")).toEqual([]);

    const newer = await within(3000, open(3));
    expect(newer).not.toBe("hung");
    expect(newer).toMatchObject({ blocked: false });
    (newer as { db: IDBDatabase }).db.close();
  });
});
