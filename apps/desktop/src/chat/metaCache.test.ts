import { beforeEach, describe, expect, it } from "vitest";
import { emptyMeta, latestMeta, rememberMeta, rememberPick } from "./metaCache";

const choices = (...ids: string[]) => ids.map((id) => ({ id, label: id }));

describe("a new chat's model", () => {
  beforeEach(() => localStorage.clear());

  it("is_the_newest_of_the_picked_family_when_claude_offers_it", () => {
    rememberMeta("seen", { ...emptyMeta, models: choices("default", "opus", "claude-opus-5-5", "claude-sonnet-5") });
    rememberPick({ model: "claude-opus-5-5", effort: "xhigh" });
    expect(latestMeta().model).toBe("opus");
    expect(latestMeta().effort).toBe("xhigh");

    rememberPick({ model: "claude-sonnet-5" });
    expect(latestMeta().model).toBe("claude-sonnet-5");
    rememberPick({ model: "claude-opus-5-5[1m]" });
    expect(latestMeta().model).toBe("claude-opus-5-5[1m]");
    rememberPick({ model: "default" });
    expect(latestMeta().model).toBe("default");
  });
});
