import { createEffect, createMemo, createSignal, on, onCleanup } from "solid-js";
import type { Pages } from "./pages";
import type { BrowserShell } from "./shell";
import { pageOf } from "./site";

type Found = { at: number; of: number };

/** Find in the page in front, until it is closed or another page takes its place. */
export function createFind(shell: BrowserShell, pages: Pages) {
  const [page, setPage] = createSignal<string>();
  const [text, setText] = createSignal("");
  const [found, setFound] = createSignal<Found | "failed">();
  let asked = 0;

  const box = () => document.querySelector<HTMLInputElement>(".page-find-box");

  function end() {
    const id = page();
    if (id === undefined) return;
    asked++;
    setPage();
    setText("");
    setFound();
    void shell.endFind(id).catch(() => {});
  }

  async function look(back: boolean) {
    const id = page();
    const mine = ++asked;
    if (id === undefined || text() === "") return;
    const answer = await shell.find(id, text(), back).catch(() => "failed" as const);
    if (mine === asked) setFound(answer);
  }

  const place = createMemo(() => {
    const id = pages.front();
    const url = id === undefined ? undefined : pages.of(id)?.url;
    return url === undefined ? undefined : `${id} ${pageOf(url)}`;
  });
  createEffect(on(place, end, { defer: true }));
  onCleanup(end);

  return {
    shown: () => page() !== undefined,
    text,
    /** Undefined until the page has answered. */
    found,
    /** Shows it with the keyboard in it, also when it is open already. */
    open() {
      const id = pages.front();
      if (id === undefined || pages.of(id) === undefined) return;
      pages.takeKeyboard();
      setPage(id);
      box()?.focus();
      box()?.select();
    },
    search(typed: string) {
      setText(typed);
      if (typed !== "") return void look(false);
      asked++;
      setFound();
      const id = page();
      if (id !== undefined) void shell.endFind(id).catch(() => {});
    },
    next: () => void look(false),
    previous: () => void look(true),
    end,
  };
}

export type Find = ReturnType<typeof createFind>;
