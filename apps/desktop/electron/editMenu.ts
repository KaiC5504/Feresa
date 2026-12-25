import { type ContextMenuParams, clipboard, Menu, type MenuItemConstructorOptions, type WebContents } from "electron";
import type { Life } from "./life";

/** The menu of a right click where the interface has none of its own: for text, a link or a picture. */
export function editMenu(contents: WebContents, life: Life) {
  life.to(contents).on("context-menu", (_event, on) => {
    const items = itemsFor(contents, on);
    if (items.length > 0) Menu.buildFromTemplate(items).popup();
  });
}

function itemsFor(contents: WebContents, { isEditable, editFlags, selectionText, linkURL, mediaType, x, y }: ContextMenuParams) {
  const items: MenuItemConstructorOptions[] = [];
  if (linkURL !== "") items.push({ label: "Copy link", click: () => clipboard.writeText(linkURL) });
  if (mediaType === "image") items.push({ label: "Copy image", click: () => contents.copyImageAt(x, y) });
  if (isEditable) {
    items.push(
      { label: "Undo", role: "undo", enabled: editFlags.canUndo },
      { label: "Redo", role: "redo", enabled: editFlags.canRedo },
      { type: "separator" },
      { label: "Cut", role: "cut", enabled: editFlags.canCut },
      { label: "Copy", role: "copy", enabled: editFlags.canCopy },
      { label: "Paste", role: "paste", enabled: editFlags.canPaste },
      { label: "Select all", role: "selectAll", enabled: editFlags.canSelectAll },
    );
  } else if (selectionText !== "") {
    items.push({ label: "Copy", role: "copy" });
  }
  return items;
}
