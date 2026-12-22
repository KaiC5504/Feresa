import { beforeEach, describe, expect, it } from "vitest";
import { emptyMeta, latestMeta, rememberMeta, rememberPick } from "./metaCache";

describe("the last picks", () => {
  beforeEach(() => localStorage.clear());

  it("follow_a_chat_moved_to_the_newest_of_its_family", () => {
    rememberPick({ model: "claude-opus-5-5", effort: "xhigh" });
    rememberMeta("moved", { ...emptyMeta, model: "claude-opus-5-5" });
    rememberMeta("moved", { ...emptyMeta, model: "opus" });
    expect(latestMeta().model).toBe("opus");
    expect(latestMeta().effort).toBe("xhigh");

    // A change to another family is no move, and a chat that was not on the pick moves alone.
    rememberMeta("moved", { ...emptyMeta, model: "sonnet" });
    rememberMeta("other", { ...emptyMeta, model: "claude-fable-5-1" });
    rememberMeta("other", { ...emptyMeta, model: "fable" });
    expect(latestMeta().model).toBe("opus");
  });
});
