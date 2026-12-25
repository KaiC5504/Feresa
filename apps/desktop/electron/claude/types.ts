/** Of the native module. */
export interface ClaudeWork {
  turnOn(on: boolean): void;
  /** For Claude's next answer. */
  note(text: string): void;
  takeNotes(): string[];
  isWaitingForData(): boolean;
  newDocument(): void;
  network(event: string, told: unknown): void;
  /** A console message, or an error nobody caught. */
  word(event: string, told: unknown): void;
  forgetWords(): void;
  /** `earlier`: what the page itself knows of its requests. */
  log(earlier: unknown): string;
  /** For the next one of the page. */
  keep(): unknown;
}

export type KeyEvent = { key: string; modifiers: number; text?: string };

/** What Claude's tools need of the developer tools, which share the page's line with them. */
export interface SharedTools {
  /** How much smaller than its own size a phone's page is drawn. */
  scaleOf(id: string): number;
  /** The console is about to be told from its start. */
  consoleAgain(id: string): void;
  /** Whether the owner's mouse touches the page can have changed. */
  setMouse(id: string): void;
}
