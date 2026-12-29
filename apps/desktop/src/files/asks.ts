import type { Connection } from "../client/connection";
import { onEvent } from "../client/watch";
import type { AppState } from "../state/app";
import { listen } from "../ui/listen";
import type { OpenFiles } from "./openFiles";

/** After the last key, the owner counts as typing this long. */
const TYPING_MS = 5_000;

/**
 * Opens the files chats ask the owner to do something in. One comes to the front only where that
 * takes nothing from the owner; else its tab waits with its mark. Call inside a reactive root.
 */
export function createFileAsks(
  conn: Connection,
  state: Pick<AppState, "openFile" | "selectedSession">,
  files: OpenFiles,
  /** Something else has the tabs' place, a web page has the keyboard, or a menu or dialog is open. */
  taken: () => boolean,
) {
  let lastKey = Number.NEGATIVE_INFINITY;
  listen(window, "keydown", () => (lastKey = Date.now()), true);

  function typing() {
    if (Date.now() - lastKey < TYPING_MS) return true;
    const field = document.activeElement;
    return (field instanceof HTMLInputElement || field instanceof HTMLTextAreaElement) && field.value !== "";
  }

  onEvent(conn, "files.asked", ({ session_id, thread_id, path, line, message }) => {
    const behind = session_id !== state.selectedSession()?.id || taken() || typing();
    if (line !== undefined) files.of(session_id, path).goTo({ line });
    state.openFile(session_id, path, {
      note: { thread: thread_id, message, ...(line === undefined ? {} : { line }) },
      behind,
    });
  });
}
