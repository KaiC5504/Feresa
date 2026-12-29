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
