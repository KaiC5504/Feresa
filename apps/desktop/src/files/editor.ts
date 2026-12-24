import { defaultKeymap, history, historyKeymap, indentWithTab, isolateHistory } from "@codemirror/commands";
import {
  bracketMatching,
  indentOnInput,
  indentUnit,
  LanguageDescription,
  syntaxHighlighting,
} from "@codemirror/language";
import { languages } from "@codemirror/language-data";
import { diff, unifiedMergeView } from "@codemirror/merge";
import { closeSearchPanel, openSearchPanel, search, searchKeymap } from "@codemirror/search";
import {
  Compartment,
  EditorSelection,
  EditorState,
  type Extension,
  RangeSet,
  StateEffect,
  StateField,
  Text,
  Transaction,
} from "@codemirror/state";
import {
  Decoration,
  drawSelection,
  EditorView,
  gutterLineClass,
  GutterMarker,
  highlightActiveLine,
  highlightActiveLineGutter,
  highlightSpecialChars,
  keymap,
  lineNumbers,
  type ViewUpdate,
  WidgetType,
} from "@codemirror/view";
import { tagHighlighter, tags } from "@lezer/highlight";
import { findPanel } from "./FindBar";
import type { OpenFile } from "./openFiles";

/** Classes only: every colour is in editor.css. */
const colours = tagHighlighter([
  { tag: [tags.keyword, tags.modifier, tags.operatorKeyword, tags.self, tags.null, tags.bool, tags.tagName], class: "ed-keyword" },
  { tag: [tags.string, tags.special(tags.string), tags.regexp, tags.attributeValue, tags.inserted], class: "ed-string" },
  { tag: [tags.comment, tags.meta, tags.processingInstruction], class: "ed-comment" },
  { tag: [tags.number, tags.atom, tags.unit, tags.color, tags.escape, tags.character], class: "ed-number" },
  {
    tag: [
      tags.function(tags.variableName),
      tags.function(tags.propertyName),
      tags.function(tags.definition(tags.variableName)),
      tags.definition(tags.propertyName),
      tags.typeName,
      tags.className,
      tags.namespace,
      tags.macroName,
      tags.attributeName,
      tags.labelName,
      tags.link,
      tags.url,
    ],
    class: "ed-name",
  },
  { tag: tags.heading, class: "ed-heading" },
  { tag: tags.strong, class: "ed-strong" },
  { tag: tags.emphasis, class: "ed-emphasis" },
  { tag: [tags.strikethrough, tags.deleted], class: "ed-struck" },
]);

const nameOf = (path: string) => path.split("/").pop()!;
const languageOf = (path: string) =>
  /^\.env(\.|$)/.test(nameOf(path))
    ? LanguageDescription.matchLanguageName(languages, "properties")
    : LanguageDescription.matchFilename(languages, nameOf(path));
/** Files of prose, whose lines are as long as a paragraph. */
const PROSE = /\.(md|markdown|mdx|txt|log|rst|adoc)$/i;

const asDoc = (text: string) => Text.of(text.split("\n"));
const lineIn = (doc: Text, line: number) => Math.max(1, Math.min(line, doc.lines));

class NoteWidget extends WidgetType {
  constructor(readonly box: HTMLElement) {
    super();
  }
  override eq(other: NoteWidget) {
    return other.box === this.box;
  }
  toDOM() {
    return this.box;
  }
  override ignoreEvent() {
    return true;
  }
}

const askedNumber = new (class extends GutterMarker {
  override elementClass = "ed-asked-number";
})();
const setNote = StateEffect.define<{ line: number; box: HTMLElement } | undefined>();
/** Where the line a chat asks about starts, and its words, shown right under it. */
const note = StateField.define<{ pos: number; box: HTMLElement } | undefined>({
  create: () => undefined,
  update(now, change) {
    let next = now && change.docChanged ? { ...now, pos: change.changes.mapPos(now.pos, 1) } : now;
    for (const effect of change.effects) {
      if (!effect.is(setNote)) continue;
      const { doc } = change.state;
      next = effect.value && { pos: doc.line(lineIn(doc, effect.value.line)).from, box: effect.value.box };
    }
    return next;
  },
  provide: (field) => [
    // Made anew from the place alone: an edit of the whole line would take marks on it along.
    EditorView.decorations.compute([field, "doc"], (state) => {
      const asked = state.field(field);
      if (asked === undefined) return Decoration.none;
      const line = state.doc.lineAt(asked.pos);
      // Before the next line, not after this one: with a block there the library loses the line break
      // when this line is typed in.
      const last = line.to === state.doc.length;
      const words = Decoration.widget({ widget: new NoteWidget(asked.box), block: true, side: last ? 1 : -1 });
      return Decoration.set([
        Decoration.line({ class: "ed-asked" }).range(line.from),
        words.range(last ? line.to : line.to + 1),
      ]);
    }),
    gutterLineClass.compute([field, "doc"], (state) => {
      const asked = state.field(field);
      return asked === undefined ? RangeSet.empty : RangeSet.of([askedNumber.range(state.doc.lineAt(asked.pos).from)]);
    }),
  ],
});

type Kept = { state: EditorState; scroll: StateEffect<unknown> };

/** Without the one that opens a box of the library's own look. */
const findKeys = searchKeymap.filter((binding) => binding.key !== "Mod-Alt-g");

const language = new Compartment();
const compared = new Compartment();

function newState(file: OpenFile): EditorState {
  let saved: { text: string; doc: Text } | undefined;
  /** Told apart by the lines, which costs nothing for those an edit left alone. */
  const isSaved = (doc: Text) => {
    const { text } = file.base();
    if (saved?.text !== text) saved = { text, doc: asDoc(text) };
    return doc.eq(saved.doc);
  };
  const extensions: Extension[] = [
    lineNumbers(),
    highlightActiveLineGutter(),
    highlightActiveLine(),
    highlightSpecialChars(),
    history(),
    drawSelection(),
    indentOnInput(),
    indentUnit.of(indentOf(file.text())),
    bracketMatching(),
    syntaxHighlighting(colours),
    search({ top: true, createPanel: findPanel }),
    keymap.of([...defaultKeymap, ...findKeys, ...historyKeymap, indentWithTab]),
    EditorState.lineSeparator.of("\n"),
    EditorView.clipboardInputFilter.of((text) => text.replace(/\r\n?/g, "\n")),
    EditorView.contentAttributes.of({ "aria-label": nameOf(file.path), spellcheck: "false" }),
    PROSE.test(file.path) ? EditorView.lineWrapping : [],
    EditorView.updateListener.of((update: ViewUpdate) => {
      if (!update.docChanged) return;
      const { doc } = update.state;
      file.edited(() => doc.toString(), !isSaved(doc));
    }),
    note,
    language.of([]),
    compared.of([]),
  ];
  return EditorState.create({ doc: asDoc(file.text()), extensions });
}

/** What one step in is in this file: a tab, or as many spaces as its first indented line has. */
function indentOf(text: string): string {
  const step = /^(\t| {2,8})\S/m.exec(text)?.[1];
  return step ?? "  ";
}

export interface Editor {
  /** `box` is shown under the line; without a line there is no note. */
  note(line: number | undefined, box: HTMLElement): void;
  /** Shows how the text differs from `other`. */
  compare(other: string | undefined): void;
  goTo(line: number): void;
  find(): void;
  focus(): void;
  destroy(): void;
}

/** Puts the file's text in `parent`, as it was left when its tab last went behind. */
export function openEditor(file: OpenFile, parent: HTMLElement): Editor {
  const kept = file.kept as Kept | undefined;
  const view = new EditorView({
    state: kept?.state ?? newState(file),
    parent,
    ...(kept === undefined ? {} : { scrollTo: kept.scroll as never }),
  });
  const letGo = file.shows((texts, undoable) => {
    for (const text of texts) {
      const now = view.state.doc.toString();
      view.dispatch({
        // Only what differs, so the cursor and the place on screen stay where they are.
        changes: diff(now, text, { scanLimit: 500, timeout: 200 }).map(({ fromA, toA, fromB, toB }) => ({
          from: fromA,
          to: toA,
          insert: asDoc(text.slice(fromB, toB)),
        })),
        annotations: undoable ? isolateHistory.of("full") : Transaction.addToHistory.of(false),
      });
    }
  });
  let gone = false;
  if (kept === undefined)
    void languageOf(file.path)
      ?.load()
      .then(
        (support) => !gone && view.dispatch({ effects: language.reconfigure(support) }),
        // Without its colours the text is still there to edit.
        (error: unknown) => console.warn(`no colours for ${nameOf(file.path)}`, error),
      );

  return {
    note(line, box) {
      view.dispatch({ effects: setNote.of(line === undefined ? undefined : { line, box }) });
    },
    compare(other) {
      const shown = other === undefined ? [] : unifiedMergeView({ original: asDoc(other), mergeControls: false, gutter: false });
      view.dispatch({ effects: compared.reconfigure(shown) });
    },
    goTo(number) {
      const line = view.state.doc.line(lineIn(view.state.doc, number));
      view.dispatch({
        selection: EditorSelection.cursor(line.to),
        effects: EditorView.scrollIntoView(line.from, { y: "center" }),
      });
    },
    find: () => void openSearchPanel(view),
    focus: () => view.focus(),
    destroy() {
      gone = true;
      letGo();
      closeSearchPanel(view);
      view.dispatch({ effects: [setNote.of(undefined), compared.reconfigure([])] });
      file.kept = { state: view.state, scroll: view.scrollSnapshot() } satisfies Kept;
      view.destroy();
    },
  };
}
