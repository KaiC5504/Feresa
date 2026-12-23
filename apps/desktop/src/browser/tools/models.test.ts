import { createRoot } from "solid-js";
import { describe, expect, it } from "vitest";
import type { Ask } from "./console";
import { attributesText, createElements, rewritten, rulesOf } from "./elements";
import { createNetwork } from "./network";
import type { CssProperty, DomNode, RemoteObject } from "./protocol";
import { shownArgs, shownException, shownValue } from "./values";

const range = { startLine: 0, startColumn: 0, endLine: 0, endColumn: 1 };
const property = (name: string, value: string, more: Partial<CssProperty> = {}): CssProperty => ({
  name,
  value,
  text: `${name}: ${value};`,
  range,
  ...more,
});
const rule = (selector: string, cssProperties: CssProperty[], origin = "regular") => ({
  rule: { origin, selectorList: { text: selector }, style: { styleSheetId: "s", range, cssProperties } },
});

describe("values", () => {
  it("shows_what_the_console_got_on_one_line", () => {
    const list: RemoteObject = {
      type: "object",
      subtype: "array",
      preview: {
        type: "object",
        subtype: "array",
        overflow: true,
        properties: [
          { name: "0", type: "string", value: "a" },
          { name: "1", type: "number", value: "2" },
        ],
      },
    };
    expect(shownValue(list)).toBe('["a", 2, …]');
    expect(shownValue({ type: "string", value: "plain" })).toBe("plain");
    expect(shownValue({ type: "number", unserializableValue: "-0" })).toBe("-0");
    expect(shownValue({ type: "object", subtype: "null", value: null })).toBe("null");
  });

  it("fills_in_a_messages_places", () => {
    const [format, style, count, more] = [
      { type: "string", value: "%cgot %d of 100%%" },
      { type: "string", value: "color: red" },
      { type: "number", value: 3, description: "3" },
      { type: "string", value: "more" },
    ] as RemoteObject[];
    expect(shownArgs([format!, style!, count!, more!])).toEqual({ text: "got 3 of 100%", rest: [more] });
  });

  it("an_exception_names_where_it_was_thrown", () => {
    const thrown = {
      text: "Uncaught",
      lineNumber: 6,
      columnNumber: 0,
      url: "http://localhost/app.js?v=1",
      exception: { type: "object", subtype: "error", description: "TypeError: x" } as RemoteObject,
    };
    expect(shownException(thrown)).toEqual({
      text: "Uncaught TypeError: x",
      place: { short: "app.js:7", whole: "http://localhost/app.js?v=1:7" },
    });
  });
});

describe("styles", () => {
  it("marks_what_a_stronger_rule_overrides", () => {
    const rules = rulesOf({
      matchedCSSRules: [
        rule("h1", [property("display", "block")], "user-agent"),
        rule("h1", [property("color", "green"), property("margin", "1px", { important: true })]),
        rule(".title", [property("color", "red"), property("margin", "0")]),
      ],
    });
    expect(rules.map(({ selector, fixed }) => [selector, fixed])).toEqual([
      [".title", false],
      ["h1", false],
      ["h1", true],
    ]);
    const overridden = rules.map(({ properties }) => properties.map((one) => one.overridden));
    expect(overridden).toEqual([[false, true], [true, false], [false]]);
  });

  it("writes_a_rule_anew", () => {
    const color = property("color", "red", { text: "color: red" });
    const style = { cssProperties: [color, property("margin", "0"), property("margin-top", "0", { text: undefined, range: undefined })] };
    expect(rewritten(style, { property: color, to: "color: blue" })).toBe("color: blue; margin: 0;");
    expect(rewritten(style, { property: color, to: "" })).toBe("margin: 0;");
    expect(rewritten(style, { to: "gap: 4px" })).toBe("color: red; margin: 0; gap: 4px;");
  });

  it("attributes_are_written_as_in_a_page", () => {
    expect(attributesText({ attributes: ["title", 'a "b"', "hidden", ""] } as DomNode)).toBe('title="a &quot;b&quot;" hidden');
  });
});

describe("network", () => {
  it("a_redirect_is_a_row_of_its_own", () => {
    createRoot((end) => {
      const network = createNetwork((async () => ({})) as Ask);
      const request = (url: string) => ({ url, method: "GET", headers: {} });
      network.heard("Network.requestWillBeSent", { requestId: "1", loaderId: "l", timestamp: 1, type: "Document", request: request("/old") });
      const redirectResponse = { status: 302, statusText: "Found", headers: {}, mimeType: "" };
      network.heard("Network.requestWillBeSent", {
        requestId: "1", loaderId: "l", timestamp: 2, type: "Document", request: request("/new"), redirectResponse,
      });
      network.heard("Network.loadingFailed", { requestId: "1", timestamp: 3, errorText: "net::ERR_FAILED" });
      expect(network.requests().map(({ url, status, failed }) => [url, status, failed])).toEqual([
        ["/old", 302, undefined],
        ["/new", undefined, "net::ERR_FAILED"],
      ]);
      network.keepOnly("other");
      expect(network.requests()).toEqual([]);
      end();
    });
  });
});

describe("elements", () => {
  it("reads_the_page_anew_after_it_was_dropped", async () => {
    let reads = 0;
    const ask = (async (method: string) => {
      if (method !== "DOM.getDocument") return {};
      reads += 1;
      return { root: { nodeId: 1, nodeType: 9, nodeName: "#document", localName: "", nodeValue: "", children: [] } };
    }) as Ask;
    await createRoot(async (end) => {
      const elements = createElements(ask);
      await elements.load();
      await elements.load();
      expect(reads).toBe(1);
      elements.heard("DOM.documentUpdated", {});
      await elements.load();
      expect(reads).toBe(2);
      elements.drop();
      elements.heard("DOM.documentUpdated", {});
      expect(elements.root()).toBeUndefined();
      await elements.load();
      expect(reads).toBe(3);
      end();
    });
  });
});
