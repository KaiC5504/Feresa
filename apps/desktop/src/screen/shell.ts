/** What the Screen tab needs from the program around the page. */
export interface ScreenShell {
  /** Opens a connection to the core at `path`, which begins with `/screen/`. */
  connect(path: string): Promise<WebSocket>;
  /** The text on this device's clipboard; none when a password manager marked it as for nobody else. */
  copied(): Promise<string | undefined>;
  /** Puts a PNG in Downloads, and answers with the file's name. */
  save(name: string, png: Uint8Array): Promise<string>;
  /** Whether the window can be seen, so neither minimised nor closed to the tray, which the page cannot tell itself: once at first, then as it changes. */
  onSeen(handler: (seen: boolean) => void): () => void;
}
