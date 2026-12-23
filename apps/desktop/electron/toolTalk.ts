import type { ToolLevel } from "../src/browser/shell";

/** What the interface may ask of a page. */
export const METHODS = new Set([
  "CSS.getMatchedStylesForNode",
  "CSS.setStyleTexts",
  "DOM.getDocument",
  "DOM.pushNodesByBackendIdsToFrontend",
  "DOM.removeNode",
  "DOM.requestChildNodes",
  "DOM.resolveNode",
  "DOM.setAttributesAsText",
  "DOM.setNodeValue",
  "DOM.undo",
  "Network.getRequestPostData",
  "Network.getResponseBody",
  "Overlay.hideHighlight",
  "Overlay.highlightNode",
  "Overlay.setInspectMode",
  "Page.captureScreenshot",
  "Runtime.callFunctionOn",
  "Runtime.evaluate",
  "Runtime.getProperties",
]);

export const HEARD = new Set([
  "DOM.attributeModified",
  "DOM.attributeRemoved",
  "DOM.characterDataModified",
  "DOM.childNodeCountUpdated",
  "DOM.childNodeInserted",
  "DOM.childNodeRemoved",
  "DOM.documentUpdated",
  "DOM.setChildNodes",
  "Log.entryAdded",
  "Network.loadingFailed",
  "Network.loadingFinished",
  "Network.requestWillBeSent",
  "Network.responseReceived",
  "Overlay.inspectModeCanceled",
  "Overlay.inspectNodeRequested",
  "Page.frameNavigated",
  "Page.loadEventFired",
  "Runtime.consoleAPICalled",
  "Runtime.exceptionThrown",
  "Runtime.executionContextsCleared",
]);

const SECRETS = new Set(["cookie", "set-cookie", "headerstext", "requestheaderstext"]);

export function withoutCookies(told: unknown): unknown {
  if (Array.isArray(told)) return told.map(withoutCookies);
  if (typeof told !== "object" || told === null) return told;
  return Object.fromEntries(
    Object.entries(told).map(([name, value]) => [name, SECRETS.has(name.toLowerCase()) ? "(hidden)" : withoutCookies(value)]),
  );
}

/** Whether the interface wants to hear this at `level`. */
export function isWanted(level: ToolLevel, event: string, told: { type?: string; entry?: { level: string } }): boolean {
  if (level !== "errors") return level === "all";
  switch (event) {
    case "Runtime.exceptionThrown":
    case "Page.frameNavigated":
      return true;
    case "Runtime.consoleAPICalled":
      return told.type === "error" || told.type === "assert";
    case "Log.entryAdded":
      return told.entry?.level === "error";
    default:
      return event.startsWith("Overlay.");
  }
}
