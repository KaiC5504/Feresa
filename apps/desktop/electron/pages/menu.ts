import { clipboard, type ContextMenuParams, dialog, Menu, type MenuItemConstructorOptions } from "electron";
import type { OpenPage } from "./page";
import { rust } from "./native";
import type { Shell } from "../shell";

/** The page's own right-click menu, with what a browser has there. */
export function contextMenu(page: OpenPage, at: ContextMenuParams, shell: Shell, openTab: (url: string, from: Electron.Referrer) => void) {
  const { contents } = page;
  const { navigationHistory: history } = contents;
  const { linkURL, srcURL, mediaType, editFlags, isEditable, selectionText } = at;
  const saves = rust.maySave(contents.getURL(), [at.frameURL, linkURL, srcURL]);
  const from = { url: at.frameURL || at.pageURL, policy: at.referrerPolicy.policy };
  const groups: MenuItemConstructorOptions[][] = [];
  if (linkURL !== "")
    groups.push([
      { label: "Open link in new tab", click: () => openTab(linkURL, from) },
      { label: "Copy link address", click: () => clipboard.writeText(linkURL) },
      { label: "Save link", visible: saves && /^https?:/.test(linkURL), click: () => contents.downloadURL(linkURL) },
    ]);
  if (mediaType === "image")
    groups.push([
      { label: "Open image in new tab", visible: /^https?:/.test(srcURL), click: () => openTab(srcURL, from) },
      { label: "Save image", visible: saves && srcURL !== "", click: () => contents.downloadURL(srcURL) },
      { label: "Copy image", click: () => contents.copyImageAt(at.x, at.y) },
      { label: "Copy image address", visible: srcURL !== "", click: () => clipboard.writeText(srcURL) },
    ]);
  if (isEditable)
    groups.push(
      [
        { label: "Undo", enabled: editFlags.canUndo, click: () => contents.undo() },
        { label: "Redo", enabled: editFlags.canRedo, click: () => contents.redo() },
      ],
      [
        { label: "Cut", enabled: editFlags.canCut, click: () => contents.cut() },
        { label: "Copy", enabled: editFlags.canCopy, click: () => contents.copy() },
        { label: "Paste", enabled: editFlags.canPaste, click: () => contents.paste() },
        { label: "Paste as plain text", enabled: editFlags.canPaste, click: () => contents.pasteAndMatchStyle() },
        { label: "Select all", enabled: editFlags.canSelectAll, click: () => contents.selectAll() },
      ],
    );
  else if (selectionText.trim() !== "") groups.push([{ label: "Copy", click: () => contents.copy() }]);
  if (groups.length === 0)
    groups.push(
      [
        { label: "Back", enabled: history.canGoBack(), click: () => page.act("back") },
        { label: "Forward", enabled: history.canGoForward(), click: () => page.act("forward") },
        { label: "Reload", click: () => page.act("reload") },
      ],
      [
        { label: "Save page as…", visible: saves, click: () => void savePage(page, shell) },
        { label: "Print…", click: () => contents.print() },
      ],
    );
  groups.push([{ label: "Inspect", click: () => contents.inspectElement(at.x, at.y) }]);
  const shown = groups.map((group) => group.filter(({ visible }) => visible !== false)).filter((group) => group.length > 0);
  const menu = Menu.buildFromTemplate(shown.flatMap((group, i) => (i === 0 ? group : [{ type: "separator" as const }, ...group])));
  const { life, window } = shell;
  const forget = life.then(() => menu.closePopup(window));
  menu.popup({ ...(window === undefined ? {} : { window }), callback: forget });
}

/** Nothing of a local page: the browser itself would fetch its files, also those of a server. */
export async function savePage({ contents }: OpenPage, { window }: Shell) {
  if (window === undefined || !rust.maySave(contents.getURL(), [])) return;
  const name = contents.getTitle().replace(/[\\/:*?"<>|\p{Cc}]+/gu, " ").trim().slice(0, 100) || "page";
  const { filePath } = await dialog.showSaveDialog(window, { defaultPath: `${name}.html`, filters: [{ name: "Web page", extensions: ["html"] }] });
  if (filePath && !contents.isDestroyed()) await contents.savePage(filePath, "HTMLComplete").catch((error: Error) => console.error(`a page was not saved: ${error.message}`));
}
