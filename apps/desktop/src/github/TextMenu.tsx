import { createSignal, onCleanup, Show } from "solid-js";
import { Menu, type MenuEntry, type Point, pointAt } from "../flows/Menu";
import { GhIcon } from "./icons";
import type { ItemTools } from "./itemTools";
import { GhIconButton } from "./parts";
import type { Written } from "./TextBody";

const SAID_MS = 1200;

/** The quiet dots in a text's head: quote it, copy its link, edit it, delete it. */
export function TextMenu(props: {
  text: Written;
  tools: ItemTools;
  ref?(button: HTMLButtonElement): void;
}) {
  const [at, setAt] = createSignal<Point>();
  const [said, setSaid] = createSignal<string>();
  let timer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(timer));

  async function copy(url: string) {
    let words = "Link copied";
    try {
      await navigator.clipboard.writeText(url);
    } catch {
      words = "Could not copy";
    }
    clearTimeout(timer);
    setSaid(words);
    timer = setTimeout(() => setSaid(), SAID_MS);
  }

  const entries = (): MenuEntry[] => {
    const { tools } = props;
    const { markdown, around, id } = props.text;
    const icon = (name: "quote" | "link" | "pencil" | "bin") => () => <GhIcon name={name} />;
    const own = !tools.frozen();
    return [
      // The owner's own comments go to agents, so a text that waits must not get into one.
      ...(own && around.outside?.state !== "waiting" && markdown !== undefined && markdown.trim() !== "" ? [{ label: "Quote in a reply", icon: icon("quote"), onSelect: () => tools.quote(markdown) }] : []),
      ...(around.url ? [{ label: "Copy link", icon: icon("link"), onSelect: () => void copy(around.url!) }] : []),
      ...(own && around.can_edit && markdown !== undefined ? [{ label: "Edit", icon: icon("pencil"), onSelect: () => tools.beginEdit(id, markdown) }] : []),
      ...(own && around.can_delete
        ? [{ line: true } as const, { label: "Delete", bad: true, icon: icon("bin"), onSelect: () => void tools.askDelete(id) }]
        : []),
    ];
  };

  return (
    <span class="gh-text-tools ui-inline">
      <span class="gh-text-said" role="status">
        {said()}
      </span>
      <Show when={entries().length > 0}>
        <GhIconButton
          icon="dots"
          label={`More for ${props.text.author}'s text`}
          title="More"
          class="gh-dots"
          ref={(button) => props.ref?.(button)}
          open={at() !== undefined}
          onClick={(event) => setAt(pointAt(event.currentTarget))}
        />
      </Show>
      <Show when={at()}>{(point) => <Menu at={point()} label="Text" entries={entries()} onClose={() => setAt()} />}</Show>
    </span>
  );
}
