import { createEffect, Match, onCleanup, onMount, Show, Switch } from "solid-js";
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
  const typed = () => props.pages.typed(props.id);

  const act = (action: PageAction) => props.attempt("That did not reach the page.", () => props.pages.act(props.id, action));
  function go(event: SubmitEvent) {
    event.preventDefault();
    const text = box.value.trim();
    if (text === "") return;
    box.blur();
    void props.attempt("The page could not be opened.", () => props.pages.go(props.id, text));
  }

  const measure = () => {
    const { x, y, width, height } = area.getBoundingClientRect();
    const radius = Number.parseFloat(getComputedStyle(area).borderBottomLeftRadius) || 0;
    props.pages.setArea({ x, y, width, height, radius });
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
    if (page() === undefined && (box.value === "" || typed() !== undefined)) box.focus();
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
          onInput={() => props.pages.setTyped(props.id, box.value)}
          onFocus={() => props.pages.takeKeyboard()}
          onPointerDown={() => (clickedIn = document.activeElement !== box)}
          onClick={() => {
            if (clickedIn && box.selectionStart === box.selectionEnd) box.select();
          }}
          onKeyDown={(event) => {
            if (event.key !== "Escape" || event.isComposing) return;
            props.pages.setTyped(props.id);
            box.select();
          }}
        />
      </form>
      <div class="page-area" ref={area}>
        <Switch>
          <Match when={props.pages.problem(props.id)}>
            {(problem) => (
              <EmptyState title="This page could not be opened" text={problem()}>
                <ReloadPage onClick={() => act("reload")} />
              </EmptyState>
            )}
          </Match>
          <Match when={page()?.gone}>
            <EmptyState title="This page stopped working" text="Reload opens it again at its address.">
              <ReloadPage onClick={() => act("reload")} />
            </EmptyState>
          </Match>
        </Switch>
      </div>
    </section>
  );
}

/** The page in front as it last looked, exactly where it was, for a dialog to dim. */
export function PagePicture(props: { pages: Pages }) {
  return (
    <Show when={props.pages.picture()}>
      {(picture) => (
        <img
          class="page-still"
          src={picture().src}
          alt=""
          decoding="sync"
          style={{
            left: `${picture().at.x}px`,
            top: `${picture().at.y}px`,
            width: `${picture().at.width}px`,
            height: `${picture().at.height}px`,
            "border-radius": `0 0 ${picture().at.radius}px ${picture().at.radius}px`,
          }}
        />
      )}
    </Show>
  );
}

function ReloadPage(props: { onClick(): void }) {
  return (
    <Button kind="primary" onClick={() => props.onClick()}>
      Reload
    </Button>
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
