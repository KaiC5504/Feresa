import { onMount } from "solid-js";

/** Searches the terminal's text: Enter finds the next match, Shift+Enter the one before, Esc closes. */
export function FindBar(props: { onFind(text: string, back: boolean): void; onClose(): void }) {
  let input!: HTMLInputElement;
  onMount(() => input.focus());
  return (
    <div class="terminal-find" role="search">
      <input
        ref={input}
        type="search"
        aria-label="Find in terminal"
        placeholder="Find"
        onKeyDown={(event) => {
          if (event.key === "Enter") {
            event.preventDefault();
            props.onFind(input.value, event.shiftKey);
          } else if (event.key === "Escape") {
            event.preventDefault();
            props.onClose();
          }
        }}
      />
    </div>
  );
}
