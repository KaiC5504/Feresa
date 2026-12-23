import { describe, expect, it } from "vitest";
import { isWanted, withoutCookies } from "./toolTalk";

describe("what the developer tools are told", () => {
  it("no_cookie_reaches_them", () => {
    const told = withoutCookies({
      request: { url: "https://a.example/", headers: { Cookie: "a=1", Accept: "*" } },
      redirectResponse: { headers: { "set-cookie": "b=2" }, headersText: "Set-Cookie: b=2" },
      list: [{ requestHeadersText: "Cookie: a=1" }, null, 3],
    });
    expect(told).toEqual({
      request: { url: "https://a.example/", headers: { Cookie: "(hidden)", Accept: "*" } },
      redirectResponse: { headers: { "set-cookie": "(hidden)" }, headersText: "(hidden)" },
      list: [{ requestHeadersText: "(hidden)" }, null, 3],
    });
  });

  it("only_errors_are_told_until_they_are_open", () => {
    expect(isWanted("errors", "Runtime.exceptionThrown", {})).toBe(true);
    expect(isWanted("errors", "Runtime.consoleAPICalled", { type: "error" })).toBe(true);
    expect(isWanted("errors", "Runtime.consoleAPICalled", { type: "log" })).toBe(false);
    expect(isWanted("errors", "Log.entryAdded", { entry: { level: "error" } })).toBe(true);
    expect(isWanted("errors", "Log.entryAdded", { entry: { level: "warning" } })).toBe(false);
    expect(isWanted("errors", "Network.requestWillBeSent", {})).toBe(false);
    expect(isWanted("off", "Runtime.exceptionThrown", {})).toBe(false);
    expect(isWanted("all", "Network.requestWillBeSent", {})).toBe(true);
  });
});
