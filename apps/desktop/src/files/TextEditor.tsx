import { createEffect, type JSX, on, onCleanup, onMount } from "solid-js";
import { type Editor, openEditor } from "./editor";
import type { OpenFile } from "./openFiles";
import "./editor.css";

export function TextEditor(props: {
  file: OpenFile;
  /** Where `note` is shown; without one it is not. */
  line: number | undefined;
  note: JSX.Element;
  /** The text to show the differences from. */
  compare: string | undefined;
  /** Opens find each time it goes up. */
  finding: number;
  /** It is under the preview, where it keeps its undo steps and follows the file. */
  behind: boolean;
}) {
  const file = props.file;
  let parent!: HTMLDivElement;
  let editor!: Editor;
  const box = document.createElement("div");
  const note = <div class="file-note-row">{props.note}</div>;
  box.append(note as HTMLElement);

  onMount(() => {
    editor = openEditor(file, parent);
    onCleanup(() => editor.destroy());
    createEffect(() => editor.note(props.line, box));
    createEffect(() => editor.compare(props.compare));
    createEffect(on(() => props.finding, () => props.behind || editor.find(), { defer: true }));
    createEffect(() => {
      const wanted = file.wanted();
      if (wanted === undefined || !("line" in wanted)) return;
      editor.goTo(wanted.line);
      file.went();
    });
    createEffect(() => {
      if (props.behind) return;
      if (file.focusNext) editor.focus();
      file.focusNext = false;
    });
  });

  return <div class="file-editor ui-grow" classList={{ "file-editor-behind": props.behind }} ref={parent} />;
}
