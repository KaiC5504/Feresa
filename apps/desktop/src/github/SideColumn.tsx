import { createMemo, createSignal, For, type JSX, onMount, Show } from "solid-js";
import { Menu, type MenuEntry, type Point, pointAt } from "../flows/Menu";
import type { GithubChange } from "../protocol/GithubChange";
import type { GithubLabel } from "../protocol/GithubLabel";
import type { GithubLink } from "../protocol/GithubLink";
import { categoryOf, type GithubItem, isCategory } from "./applied";
import { GhIcon, type GhIconName } from "./icons";
import { createAsk, type ItemTools } from "./itemTools";
import { isLocal } from "./links";
import { CATEGORY_LABELS, PRIORITIES } from "./lists";
import { Labels, labelColor } from "./parts";
import type { GithubStore } from "./store";
import type { SubIssueTools } from "./SubIssues";

const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();
const capital = (text: string) => text.charAt(0).toUpperCase() + text.slice(1);
/** More people than this get a search field. */
const FEW = 8;

type MenuParts = { entries: MenuEntry[]; search?: { label: string; onInput(words: string): void }; many?: boolean; note?: string; onOpen?(): void };

/** One detail: its name, what it is now, and the plus that opens what it can be. */
function Detail(props: { title: string; change: string; canChange: boolean; menu(ask: (change: GithubChange) => void): MenuParts; tools: ItemTools; children: JSX.Element }) {
  const [at, setAt] = createSignal<Point>();
  const ask = createAsk();
  const menu = props.menu((change) => void ask.run(() => props.tools.change(change)));
  return (
    <section aria-label={props.title}>
      <h3>
        {props.title}
        <Show when={props.canChange}>
          <button
            type="button"
            class="gh-icon-button gh-plus"
            aria-label={props.change}
            title={props.change}
            aria-haspopup="menu"
            aria-expanded={at() !== undefined}
            onClick={(event) => {
              menu.onOpen?.();
              setAt(pointAt(event.currentTarget));
            }}
          >
            <GhIcon name="plus" />
          </button>
        </Show>
      </h3>
      <div class="gh-side-value">{props.children}</div>
      {/* While the menu is open it says so itself. */}
      <Show when={at() === undefined && ask.problem()}>
        {(problem) => (
          <p class="gh-error" role="alert">
            {problem()}
          </p>
        )}
      </Show>
      <Show when={at()}>
        {(point) => (
          <Menu
            at={point()}
            label={props.title}
            entries={menu.entries}
            many={menu.many}
            search={menu.search}
            note={menu.note}
            problem={ask.problem()}
            onClose={() => setAt()}
          />
        )}
      </Show>
    </section>
  );
}

/** A quiet row that turns something about the item on or off. */
function OnOff(props: { icon: GhIconName; label: string; change: GithubChange; tools: ItemTools }) {
  const ask = createAsk();
  return (
    <>
      <button type="button" class="gh-act" onClick={() => void ask.run(() => props.tools.change(props.change))}>
        <GhIcon name={props.icon} />
        {props.label}
      </button>
      <Show when={ask.problem()}>
        {(problem) => (
          <p class="gh-error" role="alert">
            {problem()}
          </p>
        )}
      </Show>
    </>
  );
}

/** What the item is filed under and who follows it, beside the timeline. */
export function SideColumn(props: {
  store: GithubStore;
  projectId: string;
  item: GithubItem;
  tools: ItemTools;
  /** An issue's page has these, where it is on GitHub. */
  subs?: SubIssueTools;
  onOpenPull?(link: GithubLink): void;
}) {
  const local = () => isLocal(props.item.summary);
  const meta = () => props.store.meta(props.projectId);
  const mayChange = () => props.item.details.can_manage && !props.tools.frozen();
  const issue = () => ("sub_issues" in props.item && !local() ? props.item : undefined);
  const linked = () => ("linked" in props.item ? props.item.linked : []);
  onMount(() => props.store.ensureMeta(props.projectId));
  // Memos, so a fresh answer that says the same does not draw an open menu anew under the focus.
  const known = createMemo(() => meta()?.value);
  const read = () => props.store.ensureMeta(props.projectId);
  const waiting = () => {
    if (known() !== undefined) return undefined;
    return meta()?.state === "failed" ? `${meta()?.message ?? "GitHub did not answer."} Open this again to retry.` : "Loading…";
  };

  function labelsMenu(ask: (change: GithubChange) => void): MenuParts {
    const [words, setWords] = createSignal("");
    const now = createMemo(() => props.item.summary.labels.map((label) => label.name).join("\n"));
    const names = createMemo(() => now().split("\n"));
    const isOn = (name: string) => names().some((label) => same(label, name));
    const isTitled = createMemo(() => props.item.summary.kind === "issue" && categoryOf(props.item.summary.title) !== undefined);
    const all = createMemo(() => {
      const own = known()?.labels ?? [];
      return [...own, ...props.item.summary.labels.filter((label) => !own.some((one) => same(one.name, label.name)))];
    }, [], { equals: (a, b) => a.length === b.length && a.every((label, i) => label.name === b[i]!.name && label.color === b[i]!.color) });
    const entry = (label: GithubLabel, shown = label.name): MenuEntry => ({
      label: shown,
      stays: true,
      get checked() {
        return isOn(label.name);
      },
      icon: () => <i class="gh-dot" style={{ background: labelColor(label.color) }} />,
      onSelect() {
        // The title says the category, so another can be picked but none taken off.
        if (isTitled() && isCategory(label.name) && isOn(label.name)) return;
        ask({ type: "label", name: label.name, on: !isOn(label.name) });
      },
    });
    const entries = createMemo((): MenuEntry[] => {
      const wanted = words().trim().toLowerCase();
      const found = all().filter((label) => label.name.toLowerCase().includes(wanted));
      const inOrder = (order: string[]) => order.flatMap((name) => found.find((label) => same(label.name, name)) ?? []);
      const priorities = inOrder(PRIORITIES);
      const categories = inOrder(CATEGORY_LABELS);
      const others = found.filter((label) => !priorities.includes(label) && !categories.includes(label)).sort((a, b) => a.name.localeCompare(b.name));
      const groups: MenuEntry[][] = [
        [{ heading: "Priority, one" }, ...priorities.map((label) => entry(label, capital(label.name.replace(/^priority:\s*/i, ""))))],
        [{ heading: isTitled() ? "Category, one; the title follows" : "Category" }, ...categories.map((label) => entry(label, capital(label.name)))],
        [{ heading: "More labels" }, ...others.map((label) => entry(label))],
      ];
      return groups.filter((group) => group.length > 1).flatMap((group, i) => (i === 0 ? group : [{ line: true } as const, ...group]));
    });
    return {
      many: true,
      search: { label: "Find a label", onInput: setWords },
      onOpen() {
        setWords("");
        read();
      },
      get entries() {
        return entries();
      },
      get note() {
        return waiting() ?? (entries().length > 0 ? undefined : words().trim() === "" ? "This project has no labels." : "No label found.");
      },
    };
  }

  function peopleMenu(ask: (change: GithubChange) => void): MenuParts {
    const [words, setWords] = createSignal("");
    const logins = createMemo(() => [...new Set([...(known()?.assignees ?? []), ...props.item.assignees])].join("\n"));
    const entries = createMemo((): MenuEntry[] =>
      logins()
        .split("\n")
        .filter((login) => login !== "" && login.toLowerCase().includes(words().trim().toLowerCase()))
        .map((login) => ({
          label: login,
          stays: true,
          get checked() {
            return props.item.assignees.includes(login);
          },
          onSelect: () => ask({ type: "assignee", login, on: !props.item.assignees.includes(login) }),
        })),
    );
    return {
      many: true,
      get search() {
        return logins().split("\n").length > FEW ? { label: "Find a person", onInput: setWords } : undefined;
      },
      onOpen() {
        setWords("");
        read();
      },
      get entries() {
        return entries();
      },
      get note() {
        return waiting() ?? (entries().length === 0 ? "Nobody found." : undefined);
      },
    };
  }

  function milestonesMenu(ask: (change: GithubChange) => void): MenuParts {
    const now = () => props.item.details.milestone;
    const entries = createMemo((): MenuEntry[] => {
      const open = known()?.milestones ?? [];
      const own = now();
      const all = own === undefined || open.some((milestone) => milestone.number === own.number) ? open : [own, ...open];
      const pick = (number?: number) => () => {
        if (number !== now()?.number) ask({ type: "milestone", ...(number === undefined ? {} : { number }) });
      };
      return [
        { label: "None", checked: own === undefined, onSelect: pick() },
        ...all.map(({ number, title, done_percent }) => ({ label: title, detail: `${done_percent}%`, checked: own?.number === number, onSelect: pick(number) })),
      ];
    });
    return {
      onOpen: read,
      get entries() {
        return entries();
      },
      get note() {
        return waiting() ?? (entries().length === 1 ? "No open milestone." : undefined);
      },
    };
  }

  return (
    <aside class="gh-side" aria-label="Details">
      <Detail title="Labels" change="Change labels" canChange={mayChange()} menu={labelsMenu} tools={props.tools}>
        <Show when={props.item.summary.labels.length > 0} fallback={<span class="gh-none">none</span>}>
          <Labels labels={props.item.summary.labels} />
        </Show>
      </Detail>
      <Show when={!local()}>
        <Detail title="Assignees" change="Change assignees" canChange={mayChange()} menu={peopleMenu} tools={props.tools}>
          <Show when={props.item.assignees.length > 0} fallback={<span class="gh-none">nobody</span>}>
            {props.item.assignees.join(", ")}
          </Show>
        </Detail>
        <Detail title="Milestone" change="Set a milestone" canChange={mayChange()} menu={milestonesMenu} tools={props.tools}>
          <Show when={props.item.details.milestone} fallback={<span class="gh-none">none</span>}>
            {(milestone) => <span>{milestone().title}</span>}
          </Show>
        </Detail>
      </Show>
      <Show when={linked().length > 0}>
        <section aria-label="Pull requests">
          <h3>Pull requests</h3>
          <div class="gh-side-value">
            <For each={linked()}>
              {(link) => (
                <button type="button" class="gh-link" onClick={() => props.onOpenPull?.(link)}>
                  #{link.number} {link.title}
                </button>
              )}
            </For>
          </div>
        </section>
      </Show>
      <Show when={!local()}>
        <section aria-label="More">
          <Show when={issue()?.sub_issues.length === 0 && mayChange() && props.subs}>
            {(subs) => (
              <button
                type="button"
                class="gh-act"
                aria-haspopup="menu"
                aria-expanded={subs().at() !== undefined}
                onClick={(event) => subs().setAt(pointAt(event.currentTarget))}
              >
                <GhIcon name="subs" />
                Add a sub-issue
              </button>
            )}
          </Show>
          <OnOff
            icon="bell"
            label={props.item.details.subscribed ? "Unsubscribe" : "Subscribe"}
            change={{ type: "subscribed", on: !props.item.details.subscribed }}
            tools={props.tools}
          />
          <Show when={mayChange()}>
            <Show when={issue()}>
              {(it) => (
                <OnOff icon="pin" label={it().pinned ? "Unpin" : "Pin to the top"} change={{ type: "pinned", on: !it().pinned }} tools={props.tools} />
              )}
            </Show>
            <OnOff
              icon="lock"
              label={props.item.details.locked ? "Unlock the conversation" : "Lock the conversation"}
              change={{ type: "locked", on: !props.item.details.locked }}
              tools={props.tools}
            />
          </Show>
        </section>
      </Show>
    </aside>
  );
}
