import { createEffect, createSignal, For, type JSX, on, onCleanup, onMount, Show } from "solid-js";
import { plain } from "../site";
import { attributesText, type Elements, pairsOf, type Row, type Rule } from "./elements";
import type { CssProperty, DomNode } from "./protocol";

const LONG_VALUE = 120;
const INDENT = 14;

export function ElementsPane(props: { elements: Elements }) {
  const [editing, setEditing] = createSignal<{ row: string; what: "attributes" | "text" }>();
  let tree!: HTMLDivElement;
  onMount(() => void props.elements.load());
  onCleanup(() => props.elements.light(undefined));
  createEffect(
    on(props.elements.selected, (id) =>
      queueMicrotask(() => id !== undefined && tree.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" })),
    ),
  );

  const own = () => props.elements.rows().filter((row) => row.part !== "close");
  function onKeyDown(event: KeyboardEvent) {
    if (event.target !== tree) return;
    const id = props.elements.selected();
    const rows = own();
    const at = rows.findIndex((row) => row.node.nodeId === id);
    const row = rows[at];
    const to = (next: Row | undefined) => next !== undefined && props.elements.select(next.node.nodeId);
    if (event.key === "ArrowDown") to(rows[at + 1]);
    else if (event.key === "ArrowUp") to(rows[at - 1]);
    else if (row === undefined) return;
    else if (event.key === "ArrowRight") row.expanded === false ? props.elements.expand(id!, true) : to(rows[at + 1]);
    else if (event.key === "ArrowLeft")
      row.expanded ? props.elements.expand(id!, false) : to(rows.find((other) => other.node.nodeId === row.node.parentId));
    else if (event.key === "Delete") void props.elements.remove(id!).catch(() => {});
    else return;
    event.preventDefault();
  }

  return (
    <div class="tools-split tools-pane-row">
      <div
        ref={tree}
        class="tools-list dom-tree"
        role="tree"
        aria-label="Elements"
        tabindex="0"
        onKeyDown={onKeyDown}
        onPointerLeave={() => props.elements.light(undefined)}
      >
        <div class="dom-rows" role="presentation">
          <For each={props.elements.rows()} fallback={<p class="tools-empty">Reading the page…</p>}>
            {(row) => (
              <TreeRow
                row={row}
                elements={props.elements}
                editing={editing()?.row === row.key ? editing()!.what : undefined}
                onEdit={(what) => setEditing(what === undefined ? undefined : { row: row.key, what })}
                focusTree={() => tree.focus()}
              />
            )}
          </For>
        </div>
      </div>
      <Styles elements={props.elements} />
    </div>
  );
}

function TreeRow(props: {
  row: Row;
  elements: Elements;
  editing?: "attributes" | "text";
  onEdit(what?: "attributes" | "text"): void;
  focusTree(): void;
}) {
  const { row } = props;
  const { node } = row;
  const id = node.nodeId;
  const selected = () => props.elements.selected() === id && row.part !== "close";
  const done = (save?: Promise<void>) => {
    props.onEdit();
    props.focusTree();
    save?.catch(() => {});
  };
  const textNode = row.part === "text" ? node : row.text;
  const Text = () => (
    <Show
      when={props.editing === "text"}
      fallback={
        <span class="dom-text" onDblClick={() => props.onEdit("text")}>
          {plain(textNode!.nodeValue.trim())}
        </span>
      }
    >
      <EditBox
        label="Text"
        value={textNode!.nodeValue}
        onDone={(text) => done(text === undefined ? undefined : props.elements.setText(textNode!.nodeId, text))}
      />
    </Show>
  );
  const parts: Record<Row["part"], () => JSX.Element> = {
    open: () => (
      <>
        <span class="dom-mark">&lt;</span>
        <span class="dom-name">{node.localName}</span>
        <Show
          when={props.editing === "attributes"}
          fallback={<Attributes node={node} onEdit={() => props.onEdit("attributes")} />}
        >
          {" "}
          <EditBox
            label="Attributes"
            value={attributesText(node)}
            onDone={(text) => done(text === undefined ? undefined : props.elements.setAttributes(id, text))}
          />
        </Show>
        <span class="dom-mark">&gt;</span>
        <Show when={row.text !== undefined}>
          <Text />
        </Show>
        <Show when={row.expanded === false}>
          <span class="dom-mark">…</span>
        </Show>
        <Show when={!row.expanded}>
          <CloseTag node={node} />
        </Show>
      </>
    ),
    close: () => <CloseTag node={node} />,
    text: () => <Text />,
    comment: () => <span class="dom-comment">{`<!--${plain(node.nodeValue.slice(0, 200))}-->`}</span>,
    doctype: () => <span class="dom-comment">{`<!doctype ${plain(node.nodeName)}>`}</span>,
    root: () => <span class="dom-comment">{node.shadowRootType === undefined ? "#document" : `#shadow-root (${node.shadowRootType})`}</span>,
  };
  return (
    <div
      class="dom-row"
      role={row.part === "close" ? "presentation" : "treeitem"}
      aria-level={row.depth + 1}
      aria-selected={row.part === "close" ? undefined : selected()}
      aria-expanded={row.expanded}
      style={{ "padding-left": `${row.depth * INDENT + 20}px` }}
      onPointerEnter={() => props.elements.light(id)}
      onClick={() => props.elements.select(id)}
    >
      <Show when={row.expanded !== undefined}>
        <button
          type="button"
          tabindex="-1"
          class="dom-fold"
          style={{ left: `${row.depth * INDENT + 4}px` }}
          aria-label={row.expanded ? "Fold" : "Unfold"}
          onClick={(event) => {
            event.stopPropagation();
            props.elements.expand(id, !row.expanded);
          }}
        />
      </Show>
      {parts[row.part]()}
    </div>
  );
}

const CloseTag = (props: { node: DomNode }) => (
  <>
    <span class="dom-mark">&lt;/</span>
    <span class="dom-name">{props.node.localName}</span>
    <span class="dom-mark">&gt;</span>
  </>
);

function Attributes(props: { node: DomNode; onEdit(): void }) {
  return (
    <span onDblClick={() => props.onEdit()}>
      <For each={pairsOf(props.node)}>
        {([name, value]) => (
          <>
            {" "}
            <span class="dom-attribute">{plain(name)}</span>
            <Show when={value !== ""}>
              <span class="dom-mark">="</span>
              <span class="dom-value" title={value.length > LONG_VALUE ? plain(value.slice(0, 2_000)) : undefined}>
                {plain(value.length > LONG_VALUE ? `${value.slice(0, LONG_VALUE)}…` : value)}
              </span>
              <span class="dom-mark">"</span>
            </Show>
          </>
        )}
      </For>
    </span>
  );
}

/** Enter or leaving it keeps what was typed; Escape does not. */
function EditBox(props: { label: string; value: string; placeholder?: string; onDone(text?: string): void }) {
  let box!: HTMLInputElement;
  let isDone = false;
  const finish = (text?: string) => {
    if (isDone) return;
    isDone = true;
    props.onDone(text === props.value ? undefined : text);
  };
  onMount(() => {
    box.focus();
    box.select();
  });
  return (
    <input
      ref={box}
      class="tools-edit"
      type="text"
      aria-label={props.label}
      placeholder={props.placeholder}
      autocomplete="off"
      spellcheck={false}
      value={props.value}
      style={{ width: `${Math.min(60, Math.max(12, props.value.length + 2))}ch` }}
      onClick={(event) => event.stopPropagation()}
      onDblClick={(event) => event.stopPropagation()}
      onBlur={() => finish(box.value)}
      onKeyDown={(event) => {
        event.stopPropagation();
        if (event.isComposing) return;
        if (event.key === "Enter") finish(box.value);
        else if (event.key === "Escape") finish();
      }}
    />
  );
}

function Styles(props: { elements: Elements }) {
  return (
    <div class="tools-list css-rules" role="region" aria-label="Styles">
      <For each={props.elements.rules()} fallback={<p class="tools-empty">Select an element to see its styles.</p>}>
        {(rule) => <RuleView rule={rule} elements={props.elements} />}
      </For>
    </div>
  );
}

function RuleView(props: { rule: Rule; elements: Elements }) {
  const { rule } = props;
  const [editing, setEditing] = createSignal<CssProperty | "new">();
  const save = (to: string | undefined, property?: CssProperty) => {
    setEditing();
    if (to !== undefined && (property !== undefined || to.trim() !== "")) void props.elements.setStyle(rule.style, { property, to }).catch(() => {});
  };
  return (
    <div class="css-rule" data-fixed={rule.fixed ? "" : undefined}>
      <Show when={rule.media}>
        <div class="css-media">@media {plain(rule.media!)}</div>
      </Show>
      <div>
        <span class="css-selector">{plain(rule.selector)}</span> {"{"}
        <Show when={rule.fixed && rule.selector !== "element.style"}>
          <span class="css-origin">browser's own</span>
        </Show>
      </div>
      <For each={rule.properties}>
        {({ property, overridden }) => (
          <div
            class="css-property"
            classList={{ "css-overridden": overridden }}
            onClick={() => !rule.fixed && property.range !== undefined && setEditing(() => property)}
          >
            <Show
              when={editing() === property}
              fallback={
                <>
                  <span class="css-name">{plain(property.name)}</span>: <Swatch property={property} />
                  <span class="css-value">{plain(property.value)}</span>;
                </>
              }
            >
              <EditBox
                label="Property"
                value={`${property.name}: ${property.value}${property.important && !/!important/.test(property.value) ? " !important" : ""}`}
                onDone={(text) => save(text, property)}
              />
            </Show>
          </div>
        )}
      </For>
      <Show when={editing() === "new"}>
        <div class="css-property">
          <EditBox label="New property" value="" placeholder="color: red" onDone={(text) => save(text)} />
        </div>
      </Show>
      <div>
        {"}"}
        <Show when={!rule.fixed && editing() !== "new"}>
          <button type="button" class="css-add" onClick={() => setEditing("new")}>
            Add a property
          </button>
        </Show>
      </div>
    </div>
  );
}

function Swatch(props: { property: CssProperty }) {
  const colour = () => /#[0-9a-f]{3,8}\b|\b(?:rgb|hsl|oklch|oklab|lab|lch)a?\([^)]*\)/i.exec(props.property.value)?.[0];
  return (
    <Show when={colour()}>
      <span class="css-swatch" style={{ "background-color": colour() }} />
    </Show>
  );
}
