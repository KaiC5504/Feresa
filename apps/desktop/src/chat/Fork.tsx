import { createSignal, Show } from "solid-js";
import { Portal } from "solid-js/web";
import { Menu, type MenuEntry, type Point } from "../flows/Menu";
import { messageOf } from "../state/app";
import { ChatIcon } from "./icons";
import "./Rewind.css";
import type { ThreadStore } from "./threadStore";

/** Makes a chat that goes on from a reply, in a new session or in a tab beside this one, and opens it. */
export type Fork = (itemId: string, newSession: boolean) => Promise<void>;

/** Under one of the agent's replies. */
export function ForkTool(props: { store: ThreadStore; itemId: string; onFork: Fork }) {
  let button!: HTMLButtonElement;
  const [menu, setMenu] = createSignal<{ at: Point; entries: MenuEntry[] }>();
  const [busy, setBusy] = createSignal(false);
  const [problem, setProblem] = createSignal<string>();

  async function attempt(work: () => Promise<void>) {
    if (busy()) return;
    setBusy(true);
    setProblem(undefined);
    try {
      await work();
    } catch (failure) {
      setProblem(messageOf(failure));
    } finally {
      setBusy(false);
    }
  }

  const fork = (newSession: boolean) => void attempt(() => props.onFork(props.itemId, newSession));

  const open = () =>
    attempt(async () => {
      const { worktree, files } = await props.store.forkCheck(props.itemId);
      const entries: MenuEntry[] = [{ label: "New tab", detail: "Same session, same files", onSelect: () => fork(false) }];
      if (worktree)
        entries.push({
          label: "New session",
          detail: files ? "A worktree of its own" : "From the branch's last commit",
          onSelect: () => fork(true),
        });
      const box = button.getBoundingClientRect();
      setMenu({ at: { x: box.left, y: box.bottom + 4 }, entries });
    });

  return (
    <>
      <button
        type="button"
        class="message-tool"
        ref={button}
        aria-haspopup="menu"
        aria-expanded={menu() !== undefined}
        aria-busy={busy()}
        onClick={() => void open()}
      >
        <ChatIcon name="branch" />
        Fork
      </button>
      <Show when={problem()}>
        {(text) => (
          <span class="notice-error" role="alert">
            {text()}
          </span>
        )}
      </Show>
      <Show when={menu()}>
        {(now) => (
          <Portal>
            <Menu at={now().at} label="Fork from this reply" entries={now().entries} onClose={() => setMenu(undefined)} />
          </Portal>
        )}
      </Show>
    </>
  );
}
