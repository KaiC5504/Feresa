import { createMemo, createSignal, onCleanup, onMount } from "solid-js";
import { Menu, type MenuEntry, type Point } from "../flows/Menu";
import type { GithubSummary } from "../protocol/GithubSummary";
import { messageOf } from "../state/app";
import { stateMark } from "./format";
import { GhIcon } from "./icons";
import type { GithubStore } from "./store";

/** Rows shown at most; more words find the rest. */
const ROWS = 30;
/** How long the typing rests before GitHub is asked. */
const RESTED_MS = 250;

/** Whether the issue is meant by a number, `12` or `#12`, or has every one of the words in its title. */
function isMeant(issue: GithubSummary, words: string) {
  const wanted = words.trim().toLowerCase();
  const number = /^#?(\d+)$/.exec(wanted)?.[1];
  if (number !== undefined && String(issue.number).startsWith(number)) return true;
  return wanted.split(/\s+/).every((word) => issue.title.toLowerCase().includes(word));
}

/** Picks another issue of the project, from those the page knows, else from what GitHub finds for the words. */
export function IssuePicker(props: {
  store: GithubStore;
  projectId: string;
  at: Point;
  label: string;
  /** The numbers that cannot be picked, the issue itself first of all. */
  not: number[];
  /** Entries under the issues. */
  more?: MenuEntry[];
  onPick(issue: GithubSummary): void;
  onClose(): void;
}) {
  const [words, setWords] = createSignal("");
  const [asked, setAsked] = createSignal<{ words: string; found: GithubSummary[]; state: "loading" | "ready"; problem?: string }>();
  let timer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(timer));
  onMount(() => {
    if (props.store.every(props.projectId, "issue").length === 0) props.store.readOpen(props.projectId, "issue");
  });

  const known = (wanted: string) =>
    props.store.every(props.projectId, "issue").filter((issue) => !props.not.includes(issue.number) && (wanted.trim() === "" || isMeant(issue, wanted)));
  // What GitHub found may have the words in its text, so it counts whatever the title says.
  const shown = createMemo(() => {
    const here = known(words());
    const found = asked()?.words === words() ? asked()!.found.filter((issue) => !props.not.includes(issue.number)) : [];
    return (here.length > 0 ? here : found).slice(0, ROWS);
  });

  function onInput(next: string) {
    setWords(next);
    clearTimeout(timer);
    setAsked();
    if (next.trim() === "" || known(next).length > 0) return;
    setAsked({ words: next, found: [], state: "loading" });
    timer = setTimeout(async () => {
      let answer: { found: GithubSummary[]; problem?: string };
      try {
        answer = { found: await props.store.search(props.projectId, next) };
      } catch (error) {
        answer = { found: [], problem: messageOf(error) };
      }
      if (words() === next) setAsked({ words: next, state: "ready", ...answer });
    }, RESTED_MS);
  }

  // The same entry for the same issue, so a list read on in the background leaves the focus where it is.
  const entries = new WeakMap<GithubSummary, MenuEntry>();
  function entryOf(issue: GithubSummary): MenuEntry {
    let entry = entries.get(issue);
    if (entry === undefined) {
      const mark = stateMark(issue);
      entry = {
        label: issue.title,
        detail: `#${issue.number}`,
        icon: () => (
          <span class={`gh-mark-icon gh-tone-${mark.tone}`}>
            <GhIcon name={mark.icon} />
          </span>
        ),
        onSelect: () => props.onPick(issue),
      };
      entries.set(issue, entry);
    }
    return entry;
  }

  const note = () => {
    if (shown().length > 0 || asked()?.problem !== undefined) return undefined;
    if (asked()?.state === "loading") return "Searching…";
    if (words().trim() !== "") return "No issue found.";
    return props.store.list(props.projectId, "issue")?.state === "loading" ? "Loading the issues…" : "No other issue.";
  };

  return (
    <Menu
      at={props.at}
      label={props.label}
      wide
      search={{ label: "Number or words of an issue", onInput }}
      entries={[...shown().map(entryOf), ...(props.more === undefined ? [] : [{ line: true } as const, ...props.more])]}
      note={note()}
      problem={asked()?.problem}
      onClose={props.onClose}
    />
  );
}
