import { Icon } from "../ui/Icon";

export function SearchBox(props: {
  ref?: HTMLInputElement | ((input: HTMLInputElement) => void);
  class?: string;
  inputClass?: string;
  label: string;
  placeholder?: string;
  value: string;
  onInput(text: string): void;
}) {
  return (
    <label class={`page-search ${props.class ?? ""}`}>
      <Icon name="find" />
      <input
        ref={props.ref as (input: HTMLInputElement) => void}
        class={props.inputClass}
        type="text"
        aria-label={props.label}
        placeholder={props.placeholder}
        autocomplete="off"
        spellcheck={false}
        value={props.value}
        onInput={(event) => props.onInput(event.currentTarget.value)}
      />
    </label>
  );
}
