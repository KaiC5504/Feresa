import { createMemo, createSignal, onCleanup, onMount } from "solid-js";
import { Menu, type MenuEntry, type MenuItem, type Point } from "../flows/Menu";
import type { GithubSummary } from "../protocol/GithubSummary";
import { messageOf } from "../state/app";
import { stateMark } from "./format";
import { GhIcon } from "./icons";
import type { GithubStore } from "./store";

/** Rows shown at most; more words find the rest. */
const ROWS = 30;
/** How long the typing rests before GitHub is asked. */
const RESTED_MS = 250;

/** The number the words are: `12` or `#12`. */
function numberIn(words: string): number | undefined {
  const digits = /^#?(\d+)$/.exec(words.trim())?.[1];
  return digits === undefined ? undefined : Number(digits);
}

/** Whether the issue's number starts with the one meant, or its title has every one of the words. */
function isMeant(issue: GithubSummary, words: string) {
  const wanted = words.trim().toLowerCase();
  const number = numberIn(words);
  if (number !== undefined && String(issue.number).startsWith(String(number))) return true;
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

  const every = () => props.store.every(props.projectId, "issue");
  const known = (wanted: string) =>
    every().filter((issue) => !props.not.includes(issue.number) && (wanted.trim() === "" || isMeant(issue, wanted)));
  /** Whether nothing GitHub could find is missing: for a number that very issue, not others it begins. */
  function isKnown(wanted: string) {
    const number = numberIn(wanted);
    return number === undefined ? known(wanted).length > 0 : every().some((issue) => issue.number === number);
  }
  // What GitHub found may have the words in its text, so it counts whatever the title says.
  const shown = createMemo(() => {
    const here = known(words());
    const found = asked()?.words === words() ? asked()!.found.filter((issue) => !props.not.includes(issue.number)) : [];
    const all = [...here, ...found.filter((issue) => !here.some((one) => one.number === issue.number))];
    const number = numberIn(words());
    return [...all.filter((issue) => issue.number === number), ...all.filter((issue) => issue.number !== number)].slice(0, ROWS);
  });
  /** What Enter in the field picks: for a number only that very issue, which may still be on its way. */
  function first() {
    const number = numberIn(words());
    const issue = shown()[0];
    return issue === undefined || (number !== undefined && issue.number !== number) ? undefined : entryOf(issue);
  }

  function onInput(next: string) {
    setWords(next);
    clearTimeout(timer);
    setAsked();
    if (next.trim() === "" || isKnown(next)) return;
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
  const entries = new WeakMap<GithubSummary, MenuItem>();
  function entryOf(issue: GithubSummary): MenuItem {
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
    if (asked()?.problem !== undefined) return undefined;
    if (asked()?.state === "loading") return "Searching…";
    if (shown().length > 0) return undefined;
    if (words().trim() !== "") return "No issue found.";
    return props.store.list(props.projectId, "issue")?.state === "loading" ? "Loading the issues…" : "No other issue.";
  };

  return (
    <Menu
      at={props.at}
      label={props.label}
      wide
      search={{ label: "Number or words of an issue", onInput, first }}
      entries={[...shown().map(entryOf), ...(props.more === undefined ? [] : [{ line: true } as const, ...props.more])]}
      note={note()}
      problem={asked()?.problem}
      onClose={props.onClose}
    />
  );
}
