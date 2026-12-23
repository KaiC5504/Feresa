import { createMemo, createSignal } from "solid-js";
import type { Ask } from "./console";
import type { CssProperty, CssStyle, DomNode, MatchedStyles } from "./protocol";

const ELEMENT = 1;
const TEXT = 3;
const COMMENT = 8;
const DOCTYPE = 10;
/** Text up to this long stands on the row of its element. */
const SHORT = 90;

export type Row = {
  key: string;
  /** Goes up when the node changes, so that only its own row is drawn anew. */
  revision: number;
  node: DomNode;
  depth: number;
  part: "open" | "close" | "text" | "comment" | "doctype" | "root";
  /** Undefined when nothing is inside. */
  expanded?: boolean;
  /** The only thing inside, on the same row. */
  text?: DomNode;
};

/** One rule, or what is written on the element itself, with what another overrides marked. */
export type Rule = {
  selector: string;
  media?: string;
  /** Of the browser itself, or of a sheet that cannot be written to. */
  fixed: boolean;
  style: CssStyle;
  properties: { property: CssProperty; overridden: boolean }[];
};

/** Colours of what is lit up in the page: Frost over the thing itself, as in the picker. */
export const HIGHLIGHT = {
  showInfo: true,
  contentColor: { r: 46, g: 155, b: 240, a: 0.25 },
  paddingColor: { r: 61, g: 214, b: 140, a: 0.25 },
  marginColor: { r: 255, g: 202, b: 22, a: 0.25 },
  borderColor: { r: 46, g: 155, b: 240, a: 0.6 },
};

const inside = (node: DomNode): DomNode[] => [
  ...(node.shadowRoots ?? []),
  ...(node.contentDocument === undefined ? [] : [node.contentDocument]),
  ...(node.children ?? []),
];
const hasInside = (node: DomNode) => (node.childNodeCount ?? 0) > 0 || inside(node).length > 0;

/** The sheet's text with one property written anew, taken out, or one more at the end. */
export function rewritten(style: CssStyle, change: { property?: CssProperty; to: string }): string {
  const written = style.cssProperties.filter((property) => property.text !== undefined && property.range !== undefined);
  const lines = written.map((property) => (property === change.property ? change.to : property.text!));
  if (change.property === undefined) lines.push(change.to);
  return lines
    .map((line) => line.trim())
    .filter((line) => line !== "")
    .map((line) => (/;$|\*\/$/.test(line) ? line : `${line};`))
    .join(" ");
}

export function rulesOf(matched: MatchedStyles): Rule[] {
  const rules: Omit<Rule, "properties">[] = [];
  if (matched.inlineStyle !== undefined)
    rules.push({ selector: "element.style", fixed: matched.inlineStyle.styleSheetId === undefined, style: matched.inlineStyle });
  // The strongest comes last.
  for (const { rule } of [...(matched.matchedCSSRules ?? [])].reverse())
    rules.push({
      selector: rule.selectorList.text,
      media: rule.media?.map(({ text }) => text).filter(Boolean).join(" and ") || undefined,
      fixed: rule.origin !== "regular" || rule.style.styleSheetId === undefined,
      style: rule.style,
    });
  const isUsed = (property: CssProperty) => property.parsedOk !== false && !property.disabled;
  const strong = new Set(
    rules.flatMap(({ style }) => style.cssProperties.filter((p) => p.important && isUsed(p)).map((p) => p.name)),
  );
  const taken = new Set<string>();
  return rules.map((rule) => {
    const shown = rule.style.cssProperties.filter((property) => property.text !== undefined || (rule.fixed && !property.implicit));
    const lastOf = new Map(shown.filter(isUsed).map((property) => [property.name, property]));
    const properties = shown.map((property) => {
      const { name } = property;
      const beaten = taken.has(name) || (strong.has(name) && !property.important) || lastOf.get(name) !== property;
      return { property, overridden: !isUsed(property) || beaten };
    });
    for (const { property, overridden } of properties) if (!overridden) taken.add(property.name);
    return { ...rule, properties };
  });
}

/** One page as a tree. It is read once somebody looks, and follows the page from then on. */
export function createElements(ask: Ask) {
  const nodes = new Map<number, DomNode>();
  const revisions = new Map<number, number>();
  const [root, setRoot] = createSignal<DomNode>();
  /** Nodes are changed in place. */
  const [version, setVersion] = createSignal(0);
  const [open, setOpen] = createSignal<ReadonlySet<number>>(new Set());
  const [selected, setSelected] = createSignal<number>();
  const [rules, setRules] = createSignal<Rule[]>([]);
  let wanted = false;
  let reading: Promise<void> | undefined;
  /** Goes up with each document, as an answer about the one before can come late. */
  let documents = 0;
  let waiting = false;

  const changed = () => {
    if (waiting) return;
    waiting = true;
    queueMicrotask(() => {
      waiting = false;
      setVersion((now) => now + 1);
    });
  };

  const redraw = ({ nodeId }: DomNode) => revisions.set(nodeId, (revisions.get(nodeId) ?? 0) + 1);

  function know(node: DomNode, parentId?: number) {
    node.parentId = parentId;
    nodes.set(node.nodeId, node);
    for (const child of inside(node)) know(child, node.nodeId);
  }
  function forget(node: DomNode) {
    nodes.delete(node.nodeId);
    revisions.delete(node.nodeId);
    inside(node).forEach(forget);
  }

  async function read() {
    const asked = documents;
    const { root: found } = await ask<{ root: DomNode }>("DOM.getDocument", { depth: 4 });
    if (asked !== documents) return;
    nodes.clear();
    know(found);
    const html = found.children?.find((node) => node.localName === "html");
    const body = html?.children?.find((node) => node.localName === "body");
    setOpen(new Set([html?.nodeId, body?.nodeId].filter((id) => id !== undefined)));
    setSelected();
    setRules([]);
    setRoot(found);
    changed();
  }

  /** Reads it if nobody has. */
  function load(): Promise<void> {
    wanted = true;
    if (root() !== undefined) return Promise.resolve();
    if (reading !== undefined) return reading;
    const now: Promise<void> = read()
      .catch(() => {})
      .finally(() => {
        if (reading === now) reading = undefined;
      });
    reading = now;
    return now;
  }

  async function readStyles() {
    const id = selected();
    if (id === undefined || nodes.get(id)?.nodeType !== ELEMENT) return void setRules([]);
    const matched = await ask<MatchedStyles>("CSS.getMatchedStylesForNode", { nodeId: id }).catch(() => ({}));
    if (selected() === id) setRules(rulesOf(matched));
  }

  function expand(id: number, on: boolean) {
    const node = nodes.get(id);
    if (node === undefined) return;
    if (on && node.children === undefined && (node.childNodeCount ?? 0) > 0)
      void ask("DOM.requestChildNodes", { nodeId: id, depth: 1 }).catch(() => {});
    setOpen((all) => {
      const next = new Set(all);
      if (on) next.add(id);
      else next.delete(id);
      return next;
    });
  }

  function select(id: number | undefined) {
    setSelected(id);
    void readStyles();
  }

  const isSame = (a: Row, b: Row) => (Object.keys({ ...a, ...b }) as (keyof Row)[]).every((name) => a[name] === b[name]);
  let drawn = new Map<string, Row>();
  const rows = createMemo<Row[]>(() => {
    version();
    const all: Row[] = [];
    const now = new Map<string, Row>();
    const add = (node: DomNode, depth: number) => {
      const { nodeType: type, nodeId: id } = node;
      const row = (part: Row["part"], more: Partial<Row> = {}) => {
        const revision = (revisions.get(id) ?? 0) + (more.text === undefined ? 0 : (revisions.get(more.text.nodeId) ?? 0));
        const fresh: Row = { key: `${id}${part}`, revision, node, depth, part, ...more };
        const before = drawn.get(fresh.key);
        const kept = before !== undefined && isSame(before, fresh) ? before : fresh;
        now.set(kept.key, kept);
        all.push(kept);
      };
      if (type === TEXT) return row("text");
      if (type === COMMENT) return row("comment");
      if (type === DOCTYPE) return row("doctype");
      const [only, ...others] = inside(node);
      if (type === ELEMENT && only?.nodeType === TEXT && others.length === 0 && only.nodeValue.length <= SHORT && node.childNodeCount !== 0)
        return row("open", { text: only });
      const expanded = hasInside(node) ? open().has(id) : undefined;
      row(type === ELEMENT ? "open" : "root", { expanded });
      if (!expanded) return;
      for (const child of inside(node)) add(child, depth + 1);
      if (type === ELEMENT) row("close");
    };
    for (const node of root()?.children ?? []) add(node, 0);
    drawn = now;
    return all;
  });

  function empty() {
    documents += 1;
    reading = undefined;
    nodes.clear();
    revisions.clear();
    setRoot();
    setSelected();
    setRules([]);
  }

  function heard(event: string, told: unknown) {
    if (event === "DOM.documentUpdated") {
      empty();
      if (wanted) void load();
      return;
    }
    if (root() === undefined && reading === undefined) return;
    const of = told as { nodeId?: number; parentId?: number; parentNodeId?: number };
    const node = nodes.get(of.nodeId ?? of.parentId ?? of.parentNodeId ?? 0);
    if (node === undefined) return;
    switch (event) {
      case "DOM.setChildNodes": {
        node.children?.forEach(forget);
        node.children = (told as { nodes: DomNode[] }).nodes;
        node.childNodeCount = node.children.length;
        for (const child of node.children) know(child, node.nodeId);
        break;
      }
      case "DOM.childNodeInserted": {
        const { previousNodeId, node: added } = told as { previousNodeId: number; node: DomNode };
        const parent = nodes.get(of.parentNodeId!)!;
        parent.children ??= [];
        parent.children.splice(parent.children.findIndex((child) => child.nodeId === previousNodeId) + 1, 0, added);
        parent.childNodeCount = parent.children.length;
        know(added, parent.nodeId);
        break;
      }
      case "DOM.childNodeRemoved": {
        const parent = nodes.get(of.parentNodeId!);
        if (parent === undefined) return;
        parent.children = parent.children?.filter((child) => child.nodeId !== of.nodeId);
        parent.childNodeCount = parent.children?.length ?? 0;
        forget(node);
        if (selected() !== undefined && !nodes.has(selected()!)) select(undefined);
        break;
      }
      case "DOM.childNodeCountUpdated":
        node.childNodeCount = (told as { childNodeCount: number }).childNodeCount;
        break;
      case "DOM.characterDataModified":
        node.nodeValue = (told as { characterData: string }).characterData;
        redraw(node);
        break;
      case "DOM.attributeModified":
      case "DOM.attributeRemoved": {
        const { name, value } = told as { name: string; value?: string };
        const pairs = pairsOf(node).filter(([known]) => known !== name || value !== undefined);
        const found = pairs.find(([known]) => known === name);
        if (found !== undefined) found[1] = value ?? "";
        else if (value !== undefined) pairs.push([name, value]);
        node.attributes = pairs.flat();
        redraw(node);
        if (node.nodeId === selected()) void readStyles();
        break;
      }
      default:
        return;
    }
    changed();
  }

  return {
    rows,
    root,
    selected,
    rules,
    load,
    /** Reads it if somebody looks and there was nothing to read yet. */
    retry() {
      if (wanted) void load();
    },
    /** Nobody looks any more, and what changes from here on is not told. */
    drop() {
      wanted = false;
      empty();
    },
    heard,
    expand,
    select,
    node: (id: number) => nodes.get(id),
    /** Opens the way to an element the page names by its number in the browser, and selects it. */
    async reveal(backendNodeId: number) {
      await load();
      const { nodeIds } = await ask<{ nodeIds: number[] }>("DOM.pushNodesByBackendIdsToFrontend", {
        backendNodeIds: [backendNodeId],
      });
      const id = nodeIds[0];
      if (!id) return;
      for (let at = nodes.get(id)?.parentId; at !== undefined; at = nodes.get(at)?.parentId) expand(at, true);
      changed();
      select(id);
    },
    light: (id: number | undefined) =>
      void (
        id === undefined
          ? ask("Overlay.hideHighlight", {})
          : ask("Overlay.highlightNode", { nodeId: id, highlightConfig: HIGHLIGHT })
      ).catch(() => {}),
    setText: (id: number, text: string) => ask<void>("DOM.setNodeValue", { nodeId: id, value: text }),
    setAttributes: (id: number, text: string) => ask<void>("DOM.setAttributesAsText", { nodeId: id, text, name: "" }),
    remove: (id: number) => ask<void>("DOM.removeNode", { nodeId: id }),
    async setStyle(style: CssStyle, change: { property?: CssProperty; to: string }) {
      const edit = { styleSheetId: style.styleSheetId, range: style.range, text: rewritten(style, change) };
      try {
        await ask("CSS.setStyleTexts", { edits: [edit] });
      } finally {
        await readStyles();
      }
    },
  };
}

export type Elements = ReturnType<typeof createElements>;

export function pairsOf(node: DomNode): [name: string, value: string][] {
  const flat = node.attributes ?? [];
  return Array.from({ length: flat.length / 2 }, (_, i) => [flat[2 * i]!, flat[2 * i + 1]!]);
}

/** As written in a page, for the box that changes them. */
export const attributesText = (node: DomNode) =>
  pairsOf(node)
    .map(([name, value]) => (value === "" ? name : `${name}="${value.replaceAll('"', "&quot;")}"`))
    .join(" ");
