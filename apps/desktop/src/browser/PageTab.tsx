import { createEffect, createSignal, on, onCleanup, onMount, Show } from "solid-js";
import { EmptyState } from "../flows/EmptyState";
import type { Attempt } from "../flows/Notice";
import { Button } from "../ui/Button";
import { Icon, type IconName } from "../ui/Icon";
import type { Pages } from "./pages";
import type { PageAction } from "./shell";
import "./PageTab.css";

/** Puts the keyboard in the address of the page in front, with what stands there selected. */
export function editAddress(pages: Pages) {
  pages.takeKeyboard();
  const box = document.querySelector<HTMLInputElement>(".page-address");
  box?.focus();
  box?.select();
}

/** One page's tab: its address row, and the area the shell lays the page over. */
export function PageTab(props: {
  id: string;
  pages: Pages;
  /** A side panel is easing open or shut, and the area with it. */
  moving: boolean;
  attempt: Attempt;
}) {
  let box!: HTMLInputElement;
  let area!: HTMLDivElement;
  const page = () => props.pages.of(props.id);
  /** What the box holds instead of the page's address: what is being typed, or was sent and has not loaded. */
  const [typed, setTyped] = createSignal<string>();
  let sentFrom: string | undefined;
  createEffect(
    on(page, (now) => {
      if (now === undefined || sentFrom === undefined || (now.loading && now.url === sentFrom)) return;
      sentFrom = undefined;
      setTyped();
    }),
  );

  const act = (action: PageAction) => props.attempt("That did not reach the page.", () => props.pages.act(props.id, action));
  function go(event: SubmitEvent) {
    event.preventDefault();
    const text = box.value.trim();
    if (text === "") return;
    setTyped(text);
    sentFrom = page()?.url ?? "";
    box.blur();
    void props.attempt("The page could not be opened.", () => props.pages.go(props.id, text));
  }

  const measure = () => {
    const { x, y, width, height } = area.getBoundingClientRect();
    props.pages.setArea({ x, y, width, height });
  };
  createEffect(() => {
    measure();
    if (!props.moving) return;
    let frame = requestAnimationFrame(function follow() {
      measure();
      frame = requestAnimationFrame(follow);
    });
    onCleanup(() => cancelAnimationFrame(frame));
  });
  onMount(() => {
    const observer = new ResizeObserver(measure);
    observer.observe(area);
    onCleanup(() => {
      observer.disconnect();
      props.pages.setArea(undefined);
    });
    if (page() === undefined && box.value === "") box.focus();
  });

  // A click into the address selects all of it, but one more places the caret.
  let clickedIn = false;

  return (
    <section class="page-tab" aria-label="Browser page">
      <form class="page-row" onSubmit={go}>
        <RowButton icon="back" label="Back" keys="Alt+ArrowLeft" disabled={!page()?.can_go_back} onClick={() => act("back")} />
        <RowButton
          icon="forward"
          label="Forward"
          keys="Alt+ArrowRight"
          disabled={!page()?.can_go_forward}
          onClick={() => act("forward")}
        />
        <RowButton
          icon={page()?.loading ? "close" : "reload"}
          label={page()?.loading ? "Stop" : "Reload"}
          keys={page()?.loading ? undefined : "F5"}
          disabled={page() === undefined}
          onClick={() => act(page()?.loading ? "stop" : "reload")}
        />
        <input
          ref={box}
          class="page-address"
          type="text"
          aria-label="Address"
          aria-keyshortcuts="Control+L"
          placeholder="Address or search"
          autocomplete="off"
          spellcheck={false}
          value={typed() ?? page()?.url ?? ""}
          onInput={() => {
            sentFrom = undefined;
            setTyped(box.value);
          }}
          onFocus={() => props.pages.takeKeyboard()}
          onPointerDown={() => (clickedIn = document.activeElement !== box)}
          onClick={() => {
            if (clickedIn && box.selectionStart === box.selectionEnd) box.select();
          }}
          onKeyDown={(event) => {
            if (event.key !== "Escape" || event.isComposing) return;
            setTyped();
            box.select();
          }}
        />
      </form>
      <div class="page-area" ref={area}>
        <Show when={page()?.gone}>
          <EmptyState title="This page stopped working" text="Reload opens it again at its address.">
            <Button kind="primary" onClick={() => void act("reload")}>
              Reload
            </Button>
          </EmptyState>
        </Show>
      </div>
    </section>
  );
}

function RowButton(props: { icon: IconName; label: string; keys?: string; disabled?: boolean; onClick(): void }) {
  return (
    <button
      type="button"
      class="page-button"
      aria-label={props.label}
      aria-keyshortcuts={props.keys}
      title={props.label}
      disabled={props.disabled}
      onClick={() => props.onClick()}
    >
      <Icon name={props.icon} />
    </button>
  );
}
