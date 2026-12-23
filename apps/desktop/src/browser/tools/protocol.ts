/** The parts of the DevTools protocol that the tools read. */

export type Preview = {
  type: string;
  subtype?: string;
  description?: string;
  overflow: boolean;
  properties: { name: string; type: string; subtype?: string; value?: string }[];
  entries?: { key?: Preview; value: Preview }[];
};

export type RemoteObject = {
  type: string;
  subtype?: string;
  className?: string;
  value?: unknown;
  unserializableValue?: string;
  description?: string;
  objectId?: string;
  preview?: Preview;
};

type CallFrame = { url: string; lineNumber: number; columnNumber: number };

export type ConsoleCall = {
  type: string;
  args: RemoteObject[];
  timestamp: number;
  stackTrace?: { callFrames: CallFrame[] };
};

export type ExceptionDetails = {
  text: string;
  url?: string;
  lineNumber: number;
  columnNumber: number;
  exception?: RemoteObject;
  stackTrace?: { callFrames: CallFrame[] };
};

export type LogEntry = { source: string; level: string; text: string; url?: string; lineNumber?: number };

export type DomNode = {
  nodeId: number;
  parentId?: number;
  backendNodeId: number;
  nodeType: number;
  nodeName: string;
  localName: string;
  nodeValue: string;
  /** Names and values in turn. */
  attributes?: string[];
  childNodeCount?: number;
  children?: DomNode[];
  contentDocument?: DomNode;
  shadowRoots?: DomNode[];
  shadowRootType?: string;
  publicId?: string;
};

type Range = { startLine: number; startColumn: number; endLine: number; endColumn: number };

export type CssProperty = {
  name: string;
  value: string;
  important?: boolean;
  implicit?: boolean;
  /** As written; a property the browser made of another has none. */
  text?: string;
  parsedOk?: boolean;
  disabled?: boolean;
  range?: Range;
};

export type CssStyle = { styleSheetId?: string; cssProperties: CssProperty[]; cssText?: string; range?: Range };

export type MatchedStyles = {
  inlineStyle?: CssStyle;
  matchedCSSRules?: {
    rule: { selectorList: { text: string }; origin: string; style: CssStyle; media?: { text: string }[] };
  }[];
};

export type Headers = Record<string, string>;

export type RequestSent = {
  requestId: string;
  loaderId: string;
  timestamp: number;
  type?: string;
  request: { url: string; method: string; headers: Headers; hasPostData?: boolean };
  redirectResponse?: Response;
};

export type Response = { url: string; status: number; statusText: string; headers: Headers; mimeType: string };
