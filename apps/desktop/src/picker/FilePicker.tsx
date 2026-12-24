import { batch, createMemo, createSignal, createUniqueId, For, onCleanup, Show } from "solid-js";
import { KindIcon } from "../chat/FileChip";
import { fileName } from "../chat/fileDrop";
import { ChatIcon, type ChatIconName } from "../chat/icons";
import { Modal } from "../flows/Modal";
import type { Project } from "../protocol/Project";
import type { DiskEntry, DiskListing, OpenedPicker, PickerShell, PlaceKind } from "../shell/host";
import { messageOf } from "../state/app";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";
import { crumbs, firstSort, keptEntries, matched, parentOf, samePath, shownDate, shownSize, type Sort, type SortBy, sorted } from "./listing";
import type { PickRequest } from "./request";
import "./FilePicker.css";

const LAST_KEY = "feresa.picker.folder";
const RECENT = 5;
/** `--disk-row` in the CSS. */
const ROW_H = 34;
/** The dialog is never taller, so no list shows more rows than fit in this. */
const TALLEST = 560;
const SPARE_ROWS = 8;
/** An answer within this shows the dialog whole at once; a slower drive shows it waiting. */
const OPEN_WAIT_MS = 150;
const SLOW_MS = 300;
/** A name longer than this may be cut off, so it shows whole on hover. */
const LONG_NAME = 40;

const PLACES: Record<PlaceKind, { label: string; icon: ChatIconName }> = {
  home: { label: "Home", icon: "home" },
  desktop: { label: "Desktop", icon: "desktop" },
  documents: { label: "Documents", icon: "doc" },
  downloads: { label: "Downloads", icon: "download" },
  screenshots: { label: "Screenshots", icon: "image" },
};
const COLUMNS: { by: SortBy; label: string }[] = [
  { by: "name", label: "Name" },
  { by: "modified", label: "Modified" },
  { by: "size", label: "Size" },
];

type RailItem = { label: string; path: string; icon: ChatIconName };

/**
 * Feresa's file and folder picker. The rows and the dialog are made once and only what a click is
 * about changes: rebuilding them shows as a blink.
 */
export function FilePicker(props: { disk: PickerShell; request: PickRequest; projects: Project[] }) {
  const files = props.request.kind === "files";
  const one = props.request.one;
  const within = props.request.within;
  const { sending, landing } = props.request;
  const title = within?.title ?? one?.title ?? (sending && `Files to send to ${sending.to}`) ?? (landing && `A folder on ${landing.on}`) ?? (files ? "Attach" : "Add project folder");
  const titleId = createUniqueId();
  const listId = createUniqueId();
  let filterBox: HTMLInputElement | undefined;
  let list: HTMLDivElement | undefined;
  // Read once: a change to a project behind the dialog must not redraw its places.
  const recent = props.projects.slice(0, RECENT).map((p): RailItem => ({ label: p.name, path: p.path, icon: "folder" }));

  const [opened, setOpened] = createSignal<OpenedPicker>();
  const [visible, setVisible] = createSignal(false);
  const [listing, setListing] = createSignal<DiskListing>();
  const [failed, setFailed] = createSignal<{ path: string; message: string }>();
  const [typing, setTyping] = createSignal(false);
  const [filter, setFilter] = createSignal("");
  const [sort, setSort] = createSignal<Sort>({ by: "name", down: false });
  const [active, setActive] = createSignal<string>();
  const [moved, setMoved] = createSignal(false);
  const [ticks, setTicks] = createSignal<ReadonlySet<string>>(new Set());
  const [firstRow, setFirstRow] = createSignal(0);
  const [waiting, setWaiting] = createSignal<string>();
  const [busy, setBusy] = createSignal(false);
  const [refused, setRefused] = createSignal<string>();
  const [choosing, setChoosing] = createSignal<PickRequest>();

  let gone = false;
  let turn = 0;
  let pending = false;
  /** Files opened by a typed path. A hidden one is missing from later listings, and must keep a row to untick. */
  const typedFiles = new Map<string, DiskEntry>();
  let slow: ReturnType<typeof setTimeout> | undefined;
  const patience = setTimeout(() => setVisible(true), OPEN_WAIT_MS);
  onCleanup(() => {
    gone = true;
    clearTimeout(patience);
    clearTimeout(slow);
    const id = opened()?.id;
    if (id !== undefined) void props.disk.closePicker(id).catch(() => {});
    props.request.answer([]);
  });

  const path = createMemo(() => failed()?.path ?? listing()?.path ?? "");
  const way = createMemo(() => {
    const all = crumbs(path());
    return within === undefined ? all : all.slice(crumbs(within.root).length - 1);
  });
  const above = () => (within === undefined || way().length > 1 ? parentOf(path()) : undefined);
  const rows = createMemo(() => {
    const wanted = filter().toLowerCase();
    const entries = failed() === undefined ? (listing()?.entries ?? []) : [];
    return sorted(wanted === "" ? entries : entries.filter((entry) => entry.name.toLowerCase().includes(wanted)), sort());
  });
  const start = createMemo(() => Math.max(0, Math.min(firstRow(), rows().length - 1) - SPARE_ROWS));
  const drawn = createMemo(() => rows().slice(start(), start() + Math.ceil(TALLEST / ROW_H) + 2 * SPARE_ROWS));
  const activeRow = createMemo(() => Math.max(0, rows().findIndex((entry) => entry.path === active())));
  const activePath = createMemo(() => rows()[activeRow()]?.path);
  const isTicked = (entry: DiskEntry) => ticks().has(entry.path);
  const rowId = (row: number) => `${listId}-${row}`;

  const rail = createMemo<{ title: string; items: RailItem[] }[]>(() => [
    { title: "Recent projects", items: recent },
    { title: landing?.on ?? "This PC", items: (opened()?.places ?? []).map((place) => ({ ...PLACES[place.kind], path: place.path })) },
    { title: "Drives", items: (opened()?.drives ?? []).map((drive) => ({ label: drive.slice(0, 2), path: drive, icon: "drive" })) },
  ]);

  function reveal(row: number) {
    if (list === undefined) return;
    const top = row * ROW_H;
    if (top < list.scrollTop) list.scrollTop = top;
    else if (top + ROW_H > list.scrollTop + list.clientHeight) list.scrollTop = top + ROW_H - list.clientHeight;
    setFirstRow(Math.floor(list.scrollTop / ROW_H));
  }

  function show(found: DiskListing, from?: string) {
    const before = listing();
    // The folder already shown keeps its order, its filter and its place.
    const again = before !== undefined && failed() === undefined && samePath(before.path, found.path);
    const typedFile = found.entries.find((entry) => entry.path === found.file);
    if (typedFile !== undefined) typedFiles.set(typedFile.path, typedFile);
    const listed = new Set(found.entries.map((entry) => entry.path));
    const held = [...typedFiles.values()].filter(
      (entry) => !listed.has(entry.path) && samePath(parentOf(entry.path) ?? "", found.path),
    );
    const entries = [...found.entries, ...held];
    batch(() => {
      setListing({ ...found, entries: again ? keptEntries(before.entries, entries) : entries });
      setFailed();
      setRefused();
      setTyping(false);
      if (!again || found.file !== undefined) setFilter("");
      if (!again) setSort(firstSort(found.path, opened()?.places ?? []));
      if (!again || found.file !== undefined) setActive(found.file ?? from);
      setMoved(false);
      if (!files) return;
      // A ticked file that has gone from its folder has no row left to untick it by.
      const here = new Set(entries.map((entry) => entry.path));
      const kept = [...ticks()].filter((tick) => here.has(tick) || !samePath(parentOf(tick) ?? "", found.path));
      if (found.file !== undefined) kept.push(found.file);
      const next = new Set(one === undefined ? kept : kept.slice(-1));
      if (next.size !== ticks().size || kept.some((tick) => !ticks().has(tick))) setTicks(next);
    });
    if (!again && list !== undefined) list.scrollTop = 0;
    if (!again || found.file !== undefined) reveal(activeRow());
    if (visible()) filterBox?.focus();
  }

  /** Whatever listing is on its way no longer counts. */
  function stopWaiting() {
    turn += 1;
    pending = false;
    clearTimeout(slow);
    setWaiting();
  }

  /** Lists a folder; a later ask wins over a slow answer. Until it answers, the old list stays. */
  async function go(to: string, from?: string): Promise<boolean> {
    const id = opened()?.id;
    if (id === undefined || busy()) return false;
    const mine = ++turn;
    pending = true;
    clearTimeout(slow);
    slow = setTimeout(() => setWaiting(to), SLOW_MS);
    try {
      const found = await props.disk.listFolder(id, to);
      if (gone || mine !== turn) return false;
      show(found, from);
      return true;
    } catch (error) {
      if (!gone && mine === turn) {
        setFailed({ path: to, message: messageOf(error) });
        if (!typing()) filterBox?.focus();
      }
      return false;
    } finally {
      if (mine === turn) {
        pending = false;
        clearTimeout(slow);
        setWaiting();
      }
    }
  }

  const place = (kind: PlaceKind) => opened()?.places.find((p) => p.kind === kind)?.path;

  async function open() {
    try {
      const answer = await props.disk.openPicker(props.request.kind);
      if (gone) return void props.disk.closePicker(answer.id).catch(() => {});
      setOpened(answer);
      const newest = [...props.projects].sort((a, b) => b.created_ms - a.created_ms)[0];
      const starts = within !== undefined
        ? [within.root]
        : files
        ? [one === undefined ? (localStorage.getItem(LAST_KEY) ?? undefined) : undefined, place("downloads")]
        : [landing === undefined ? newest && parentOf(newest.path) : landing.start];
      for (const to of [...starts, place("home"), answer.drives[0]]) {
        if (typing()) break;
        // A place clicked while a slow drive was tried first is where the owner wants to be.
        const before = turn;
        if (to !== undefined && ((await go(to)) || turn !== before + 1)) break;
      }
    } catch (error) {
      if (!gone) setFailed({ path: "", message: messageOf(error) });
    }
    if (!gone) setVisible(true);
  }
  void open();

  const up = () => {
    const parent = above();
    if (parent !== undefined) void go(parent, path());
  };

  const canTick = (entry: DiskEntry) => files && entry.pickable !== false && !((one !== undefined || sending !== undefined) && entry.folder);

  function toggle(entry: DiskEntry) {
    if (!canTick(entry)) return;
    const next = new Set(one === undefined || isTicked(entry) ? ticks() : []);
    if (!next.delete(entry.path)) next.add(entry.path);
    setTicks(next);
  }

  function choose(entry: DiskEntry) {
    if (entry.folder) void go(entry.path);
    else if (files) toggle(entry);
  }

  function onRowClick(event: MouseEvent, entry: DiskEntry) {
    // The second click of a double-click would land on whatever the first one brought there.
    if (event.detail > 1) return;
    batch(() => {
      setActive(entry.path);
      setMoved(false);
    });
    if (canTick(entry) && event.target instanceof Element && event.target.closest(".disk-tick") !== null) toggle(entry);
    else choose(entry);
  }

  const picked = () => {
    if (files) return [...ticks()];
    const at = failed() === undefined ? listing()?.path : undefined;
    return at !== undefined && (landing !== undefined || parentOf(at) !== undefined) ? [at] : [];
  };
  const action = () => {
    if (one !== undefined) return one.action;
    if (sending !== undefined) return ticks().size > 1 ? `Send ${ticks().size}` : "Send";
    if (landing !== undefined) return "Use this folder";
    if (!files) return `Add ${crumbs(path()).at(-1)?.name ?? "folder"}`;
    if (within !== undefined) return ticks().size > 1 ? `Add ${ticks().size}` : "Add";
    return ticks().size > 1 ? `Attach ${ticks().size}` : "Attach";
  };

  async function finish() {
    const id = opened()?.id;
    const paths = picked();
    // On the way into a folder, the one to add is not the one still shown.
    if (id === undefined || paths.length === 0 || busy() || (!files && pending)) return;
    setBusy(true);
    setRefused();
    try {
      await props.disk.finishPicker(id, paths);
      const from = parentOf(paths.at(-1)!);
      if (files && one === undefined && within === undefined && from !== undefined) localStorage.setItem(LAST_KEY, from);
      props.request.answer(paths);
    } catch (error) {
      setRefused(messageOf(error));
      setBusy(false);
      filterBox?.focus();
    }
  }

  const cancel = () => props.request.answer([]);

  function chooseFolder() {
    const into = sending?.into;
    if (sending === undefined || into === undefined) return;
    setChoosing({
      kind: "folder",
      landing: { on: sending.to, start: into.folder() },
      answer([folder]) {
        if (choosing() === undefined) return;
        if (folder !== undefined) into.setFolder(folder);
        setChoosing();
      },
    });
  }

  function move(by: number) {
    const next = Math.max(0, Math.min(rows().length - 1, activeRow() + by));
    setActive(rows()[next]?.path);
    setMoved(true);
    reveal(next);
  }

  function onKeyDown(event: KeyboardEvent) {
    if (event.isComposing || event.defaultPrevented) return;
    if (event.key === "Enter" && event.ctrlKey) {
      event.preventDefault();
      if (!event.repeat) void finish();
      return;
    }
    if (event.altKey && event.key === "ArrowUp") {
      event.preventDefault();
      if (!event.repeat) up();
      return;
    }
    if (event.ctrlKey || event.altKey || event.metaKey || typing()) return;
    const inFilter = event.target === filterBox;
    const steps: Record<string, number> = { ArrowDown: 1, ArrowUp: -1, PageDown: 10, PageUp: -10 };
    const step = steps[event.key];
    const entry = rows()[activeRow()];
    if (step !== undefined) {
      filterBox?.focus();
      move(step);
    } else if (event.key === "Backspace" && filter() === "") !event.repeat && up();
    else if (inFilter && event.key === "Enter") !event.repeat && entry !== undefined && choose(entry);
    else if (inFilter && event.key === " " && files && (moved() || filter() === ""))
      !event.repeat && entry !== undefined && toggle(entry);
    // Letters typed with a button in focus go to the filter too.
    else if (!inFilter && event.key.length === 1 && event.key !== " ") return filterBox?.focus();
    else return;
    event.preventDefault();
  }

  function onTypedKey(event: KeyboardEvent & { currentTarget: HTMLInputElement }) {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      leaveTyping();
      filterBox?.focus();
    } else if (event.key === "Enter" && !event.isComposing) {
      event.preventDefault();
      if (event.repeat) return;
      const opening = go(event.currentTarget.value);
      if (event.ctrlKey) void opening.then((shown) => (shown ? finish() : undefined));
    }
  }

  function startTyping() {
    if (within !== undefined) return;
    stopWaiting();
    setTyping(true);
  }

  /** What was typed and could not be opened goes with it, back to the folder before. */
  function leaveTyping() {
    if (!typing()) return;
    stopWaiting();
    const top = firstRow() * ROW_H;
    const back = failed() !== undefined && listing() !== undefined;
    batch(() => {
      setTyping(false);
      if (back) setFailed();
    });
    // The message stood where the list was, so this is a new one, at its top.
    if (back && list !== undefined) list.scrollTop = top;
    const home = place("home") ?? opened()?.drives[0];
    if (listing() === undefined && home !== undefined) void go(home);
  }

  const ask = () => {
    if (one !== undefined) return files ? "Tick a file" : "Open the folder to use";
    if (sending !== undefined) return "Tick the files to send";
    if (landing !== undefined) return "Open the folder they go into";
    return files ? `Tick files or folders to ${within === undefined ? "attach" : "copy"}` : "Open the project's folder";
  };

  const emptyText = () => {
    if (listing() === undefined) return "Opening…";
    if (landing !== undefined && filter() === "") return "No folders in this one";
    return filter() === "" ? (within?.empty ?? "This folder is empty") : "Nothing here matches";
  };

  const over = within !== undefined || landing !== undefined;
  return (
    <>
    <Show when={visible()}>
      <Modal class="disk-picker" scrimClass={over ? "disk-scrim disk-scrim-over" : "disk-scrim"} labelledBy={titleId} busy={busy()} onClose={cancel} onKeyDown={onKeyDown}>
        <div class="disk-head">
          <h2 id={titleId} class="dialog-title">
            {title}
          </h2>
          <button type="button" class="disk-icon-button" aria-label="Close" disabled={busy()} onClick={cancel}>
            <Icon name="close" />
          </button>
        </div>
        <div class="disk-body">
          <Show when={within === undefined}>
            <nav class="disk-rail" aria-label="Places">
              <For each={rail()}>
                {(group) => (
                  <Show when={group.items.length > 0}>
                    <h3 class="disk-group">{group.title}</h3>
                    <For each={group.items}>
                      {(item) => (
                        <button
                          type="button"
                          class="disk-place"
                          aria-current={samePath(item.path, path()) ? "true" : undefined}
                          onClick={() => void go(item.path)}
                        >
                          <Show when={item.icon !== "folder"} fallback={<Icon name="folder" />}>
                            <ChatIcon name={item.icon} />
                          </Show>
                          <span class="disk-name" data-truncate>
                            {item.label}
                          </span>
                        </button>
                      )}
                    </For>
                  </Show>
                )}
              </For>
            </nav>
          </Show>
          <div class="disk-main">
            <div class="disk-bar">
              <button
                type="button"
                class="disk-icon-button"
                aria-label="Up one folder"
                aria-keyshortcuts="Alt+ArrowUp"
                disabled={above() === undefined}
                onClick={up}
              >
                <ChatIcon name="up" />
              </button>
              <div
                class="disk-path"
                // The field is shorter than its box: a press beside it must not take its focus and close it.
                onMouseDown={(event) => typing() && event.target === event.currentTarget && event.preventDefault()}
                onClick={(event) => event.target === event.currentTarget && !typing() && startTyping()}
              >
                <Show
                  when={typing()}
                  fallback={
                    <For each={way()}>
                      {(crumb, i) => (
                        <>
                          <Show when={i() > 0}>
                            <ChatIcon name="chevron" class="disk-chevron" />
                          </Show>
                          <button
                            type="button"
                            class="disk-crumb"
                            onClick={(event) => {
                              if (event.detail > 1) return;
                              if (samePath(crumb.path, path())) startTyping();
                              else void go(crumb.path);
                            }}
                          >
                            {crumb.name}
                          </button>
                        </>
                      )}
                    </For>
                  }
                >
                  <input
                    ref={(input) => queueMicrotask(() => (input.focus(), input.select()))}
                    class="disk-typed"
                    aria-label="Path"
                    spellcheck={false}
                    value={path()}
                    // An answer to what stood here before must not replace what is typed now.
                    onInput={stopWaiting}
                    onKeyDown={onTypedKey}
                    onBlur={(event) => {
                      // Leaving for another window to copy a path keeps the field open to paste it in.
                      if (document.activeElement !== event.currentTarget) leaveTyping();
                    }}
                  />
                </Show>
              </div>
              <label class="disk-filter">
                <ChatIcon name="search" />
                <input
                  ref={filterBox}
                  data-autofocus
                  role="combobox"
                  aria-label="Filter this folder"
                  aria-expanded="true"
                  aria-controls={listId}
                  aria-activedescendant={activePath() === undefined ? undefined : rowId(activeRow())}
                  placeholder="Filter"
                  spellcheck={false}
                  value={filter()}
                  onInput={(event) => {
                    const value = event.currentTarget.value;
                    batch(() => {
                      setFilter(value);
                      setActive();
                      setMoved(false);
                    });
                    reveal(0);
                  }}
                />
              </label>
            </div>
            <div class="disk-columns">
              <For each={COLUMNS}>
                {(column) => (
                  <button
                    type="button"
                    class={`disk-column disk-${column.by}`}
                    aria-label={`Sort by ${column.label.toLowerCase()}`}
                    aria-pressed={sort().by === column.by}
                    onClick={() => {
                      setSort((old) => ({ by: column.by, down: old.by === column.by ? !old.down : column.by !== "name" }));
                      reveal(activeRow());
                    }}
                  >
                    {column.label}
                    <Show when={sort().by === column.by}>
                      <ChatIcon name={sort().down ? "down" : "up"} class="disk-order" />
                    </Show>
                  </button>
                )}
              </For>
            </div>
            <Show
              when={failed()}
              fallback={
                <div
                  ref={list}
                  id={listId}
                  class="disk-list"
                  role="listbox"
                  aria-label="Files and folders"
                  aria-multiselectable={files && one === undefined}
                  aria-busy={waiting() !== undefined}
                  onScroll={(event) => setFirstRow(Math.floor(event.currentTarget.scrollTop / ROW_H))}
                  onMouseDown={(event) => event.preventDefault()}
                >
                  <Show when={rows().length > 0} fallback={<p class="disk-empty">{emptyText()}</p>}>
                    <div class="disk-rows" style={{ height: `${rows().length * ROW_H}px` }}>
                      <For each={drawn()}>
                        {(entry, i) => (
                          <div
                            id={rowId(start() + i())}
                            class="disk-row"
                            role="option"
                            aria-selected={files ? isTicked(entry) : activePath() === entry.path}
                            aria-disabled={!files && !entry.folder}
                            aria-setsize={rows().length}
                            aria-posinset={start() + i() + 1}
                            data-active={activePath() === entry.path ? "" : undefined}
                            title={entry.name.length > LONG_NAME ? entry.name : undefined}
                            style={{ top: `${(start() + i()) * ROW_H}px` }}
                            onClick={(event) => onRowClick(event, entry)}
                          >
                            <Show when={files}>
                              <span
                                class="disk-tick"
                                data-on={isTicked(entry) ? "" : undefined}
                                data-none={canTick(entry) ? undefined : ""}
                              >
                                <ChatIcon name="check" />
                              </span>
                            </Show>
                            <Show when={entry.folder} fallback={<KindIcon path={entry.path} />}>
                              <Icon name="folder" />
                            </Show>
                            <span class="disk-name" data-truncate>
                              <Name name={entry.name} filter={filter()} />
                            </span>
                            <Show when={entry.repository}>
                              <span class="disk-repository" role="img" aria-label="Repository">
                                <ChatIcon name="branch" />
                              </span>
                            </Show>
                            <span class="disk-modified">{shownDate(entry.modified_ms)}</span>
                            <span class="disk-size">{shownSize(entry.size)}</span>
                          </div>
                        )}
                      </For>
                    </div>
                  </Show>
                </div>
              }
            >
              {(problem) => (
                <p class="disk-empty disk-problem" role="alert">
                  {problem().message}
                </p>
              )}
            </Show>
          </div>
        </div>
        <Show when={refused()}>
          <p class="flow-error disk-refused" role="alert">
            {refused()}
          </p>
        </Show>
        <div class="disk-foot">
          <span class="disk-picked" data-truncate>
            <Show when={waiting()} fallback={<Picked ask={ask} files={files} paths={picked()} />}>
              {(to) => `Opening ${fileName(to())}…`}
            </Show>
          </span>
          <Show when={sending?.into}>
            {(into) => (
              <span class="disk-lands">
                <span data-truncate title={into().folder()}>
                  Lands in <b>{crumbs(into().folder()).at(-1)?.name ?? into().folder()}</b> on {sending!.to}
                </span>
                <button type="button" aria-haspopup="dialog" disabled={busy()} onClick={chooseFolder}>
                  Change…
                </button>
              </span>
            )}
          </Show>
          <Button disabled={busy()} onClick={cancel}>
            Cancel
          </Button>
          <Button
            kind="primary"
            disabled={busy() || picked().length === 0 || (!files && waiting() !== undefined)}
            onClick={() => void finish()}
          >
            <span class="disk-action" data-truncate>
              {action()}
            </span>
          </Button>
        </div>
      </Modal>
    </Show>
    <Show when={choosing()} keyed>
      {(request) => <FilePicker disk={sending!.into!.disk} projects={[]} request={request} />}
    </Show>
    </>
  );
}

function Name(props: { name: string; filter: string }) {
  const parts = createMemo(() => matched(props.name, props.filter));
  return (
    <>
      {parts()[0]}
      <Show when={parts()[1] !== ""}>
        <mark>{parts()[1]}</mark>
        {parts()[2]}
      </Show>
    </>
  );
}

function Picked(props: { ask(): string; files: boolean; paths: string[] }) {
  return (
    <Show when={props.paths.length > 0} fallback={props.ask()}>
      <Show when={props.files} fallback={<code>{props.paths[0]}</code>}>
        <b>{props.paths.map(fileName).join(", ")}</b>
      </Show>
    </Show>
  );
}
