import { createEffect, createSignal, For, on, onCleanup, onMount, Show } from "solid-js";
import { Portal } from "solid-js/web";
import { onFileDrag, pickFiles } from "../chat/fileDrop";
import { useConnection } from "../client/connection";
import { ConfirmDialog } from "../flows/Dialog";
import { Menu, type MenuEntry, moveFocus, type Point } from "../flows/Menu";
import type { Attempt } from "../flows/Notice";
import { createResizable } from "../shell/resize";
import { type TerminalHandle, TerminalView } from "../terminal/TerminalView";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";
import { Skeleton } from "../ui/Skeleton";
import { FileLook } from "./FileLook";
import type { Hosts } from "./hosts";
import { isWithin, joined, lastName, shortPath } from "./paths";
import { Transfers } from "./Transfers";
import type { HostTree } from "./tree";
import "./HostTab.css";

const INDENT_PX = 16;

type Shared = {
  tree: HostTree;
  /** Where a drag would drop its files. */
  dropAt(): string | undefined;
  go(path: string): void;
  menu(path: string, folder: boolean, at: Point): void;
};

/** A terminal on a host, with the host's folders beside it. */
export function HostTab(props: { terminalId: string; host: string; running: boolean; hosts: Hosts; attempt: Attempt }) {
  const conn = useConnection();
  // The tab is made anew for another terminal.
  const tree = props.hosts.treeOf(props.terminalId, props.host);
  const edge = createResizable({ key: "feresa.host.width", min: 180, max: 560, initial: 270, edge: "right" });
  const [menu, setMenu] = createSignal<{ at: Point; label: string; entries: MenuEntry[] }>();
  const [replacing, setReplacing] = createSignal<{ folder: string; paths: string[]; there: string[] }>();
  const [dropAt, setDropAt] = createSignal<string>();
  let rows!: HTMLDivElement;
  let terminal: TerminalHandle | undefined;

  onMount(() => void tree.start());

  function go(path: string) {
    const keys = tree.keysTo(path);
    if (keys === undefined) return;
    tree.show(undefined);
    terminal?.type(keys);
    terminal?.focus();
  }

  async function sendFiles(folder: string, paths: string[], replace: boolean) {
    const { there } = await conn.request("ssh.send", { host: props.host, folder, paths, replace });
    if (there.length > 0) setReplacing({ folder, paths, there });
  }

  const send = (folder: string, paths: string[]) => {
    if (paths.length > 0) void props.attempt("Could not send that.", () => sendFiles(folder, paths, false));
  };

  const save = (path: string) =>
    void props.attempt("Could not save that.", async () => {
      await conn.request("ssh.save", { host: props.host, path });
    });

  function openMenu(path: string, folder: boolean, at: Point) {
    const copy = {
      label: "Copy path",
      onSelect: () => void navigator.clipboard?.writeText(path).catch(() => {}),
    };
    const entries: MenuEntry[] = folder
      ? [
          ...(tree.keysTo(path) === undefined ? [] : [{ label: "Go there in the command line", onSelect: () => go(path) }]),
          { label: "Send files here…", onSelect: () => void pickFiles()?.then((paths) => send(path, paths)) },
          copy,
        ]
      : [{ label: "Look inside", onSelect: () => tree.show(path) }, { label: "Save to Downloads", onSelect: () => save(path) }, copy];
    setMenu({ at, label: lastName(path), entries });
  }

  /** The folder under the pointer: a row's own, the one a file is in, or the tree's. */
  function folderAt(x: number, y: number): string | undefined {
    const hit = document.elementFromPoint(x, y);
    if (hit === null || !rows.contains(hit)) return undefined;
    return hit.closest<HTMLElement>("[data-folder]")?.dataset.folder ?? tree.root();
  }

  onCleanup(
    onFileDrag((drag) => {
      const folder = drag.type === "leave" ? undefined : folderAt(drag.x, drag.y);
      setDropAt(drag.type === "drop" ? undefined : folder);
      if (drag.type === "drop" && folder !== undefined) send(folder, drag.paths);
    }),
  );

  // The command line going somewhere brings that folder into view, once its row is there.
  createEffect(
    on([tree.cwd, () => tree.folder(tree.cwd() ?? "")?.entries !== undefined], ([cwd, known]) => {
      if (cwd === undefined || !known) return;
      queueMicrotask(() => rows.querySelector(".host-row.is-here")?.scrollIntoView({ block: "nearest" }));
    }),
  );

  // Keys would start the shell again, and arrive before its prompt.
  createEffect(() => {
    if (!props.running) tree.heard("run");
  });

  const shared: Shared = { tree, dropAt, go, menu: openMenu };

  function onKeyDown(event: KeyboardEvent) {
    const items = [...rows.querySelectorAll<HTMLElement>(".host-name")];
    const at = document.activeElement as HTMLElement;
    const opens = at.getAttribute("aria-expanded");
    if ((event.key === "ArrowRight" && opens === "false") || (event.key === "ArrowLeft" && opens === "true")) at.click();
    else if (!moveFocus(event, items)) return;
    event.preventDefault();
  }

  return (
    <div class="host-tab" style={{ "--host-w": `${edge.width()}px` }}>
      <aside class="host-side" aria-label={`Folders on ${props.host}`}>
        <header class="host-head">
          <Icon name="server" />
          <strong class="host-title" title={props.host}>
            {props.host}
          </strong>
          <Show when={tree.root()}>
            {(root) => (
              <span class="host-root" title={root()}>
                {shortPath(root(), tree.home())}
              </span>
            )}
          </Show>
          <span class="host-space" />
          <Show when={tree.root() !== undefined && tree.root() !== tree.home()}>
            <button type="button" class="host-button" aria-label="Home folder" title="Home folder" onClick={() => tree.startAt(tree.home()!)}>
              <Icon name="home" />
            </button>
          </Show>
          <Show when={tree.root() !== undefined && tree.root() !== "/"}>
            <button type="button" class="host-button" aria-label="Up one folder" title="Up one folder" onClick={() => tree.up()}>
              <Icon name="up" />
            </button>
          </Show>
          <button type="button" class="host-button" aria-label="Read again" title="Read again" onClick={() => tree.refreshAll()}>
            <Icon name="reload" />
          </button>
        </header>
        <div
          class="host-rows"
          classList={{ "is-drop": dropAt() !== undefined && dropAt() === tree.root() }}
          ref={rows}
          onKeyDown={onKeyDown}
        >
          <Show
            when={tree.root()}
            fallback={
              <Show when={tree.startFailed()} fallback={<Loading depth={0} />}>
                {(why) => (
                  <div class="host-failed" role="status">
                    <p>{why()}</p>
                    <Button size="sm" onClick={() => void tree.start()}>
                      Try again
                    </Button>
                  </div>
                )}
              </Show>
            }
          >
            {(root) => <FolderRows {...shared} path={root()} depth={0} />}
          </Show>
        </div>
        <Transfers hosts={props.hosts} host={props.host} home={tree.home()} />
      </aside>
      <edge.Handle label={`Width of the folders on ${props.host}`} class="host-resize" />
      <div class="host-main">
        <TerminalView terminalId={props.terminalId} onShell={(said) => tree.heard(said)} ref={(handle) => (terminal = handle)} />
        <Show when={tree.shown()} keyed>
          {(path) => (
            <FileLook
              host={props.host}
              path={path}
              home={tree.home()}
              onSave={() => save(path)}
              onClose={() => {
                tree.show(undefined);
                terminal?.focus();
              }}
            />
          )}
        </Show>
      </div>
      <Show when={menu()} keyed>
        {(open) => (
          <Portal>
            <Menu at={open.at} label={open.label} entries={open.entries} onClose={() => setMenu()} />
          </Portal>
        )}
      </Show>
      <Show when={replacing()} keyed>
        {({ folder, paths, there }) => (
          <Portal>
            <ConfirmDialog
              title={there.length === 1 ? `Replace ${there[0]}?` : `Replace ${there.length} files?`}
              body={`${props.host} already has ${there.length === 1 ? "a file of that name" : "files of these names"} in ${shortPath(folder, tree.home())}. What is in there now is lost.`}
              losses={there.length === 1 ? undefined : { lead: "These are replaced:", names: there }}
              action="Replace"
              onConfirm={() => sendFiles(folder, paths, true)}
              onClose={() => setReplacing()}
            />
          </Portal>
        )}
      </Show>
    </div>
  );
}

/** What is in a folder, one row each, with the open ones' own rows under them. */
function FolderRows(props: Shared & { path: string; depth: number }) {
  const folder = () => props.tree.folder(props.path);
  // Names stay the same through a new read, so the rows that are still there are kept.
  const names = () => [...(folder()?.entries?.keys() ?? [])];
  const indent = () => ({ "padding-left": `${8 + props.depth * INDENT_PX}px` });
  return (
    <Show
      when={folder()?.failed}
      fallback={
        <Show when={folder()?.entries} fallback={<Loading depth={props.depth} />}>
          <For
            each={names()}
            fallback={
              <p class="host-note" style={indent()}>
                Empty
              </p>
            }
          >
            {(name) => <Row {...props} name={name} />}
          </For>
          <Show when={folder()!.leftOut > 0}>
            <p class="host-note" style={indent()}>
              and {folder()!.leftOut.toLocaleString("en-GB")} more
            </p>
          </Show>
        </Show>
      }
    >
      {(why) => (
        <p class="host-note" role="status" style={indent()}>
          {why()}
        </p>
      )}
    </Show>
  );
}

function Row(props: Shared & { path: string; depth: number; name: string }) {
  const { tree } = props;
  const path = () => joined(props.path, props.name);
  const isFolder = () => tree.folder(props.path)?.entries?.get(props.name)?.folder === true;
  const isOpen = () => isFolder() && tree.isOpen(path());
  const isHere = () => isFolder() && tree.cwd() === path();
  /** Closed over where the command line is. */
  const holds = () => isFolder() && !isOpen() && isWithin(tree.cwd() ?? "", path());
  return (
    <>
      <div
        class="host-row"
        classList={{
          "is-here": isHere() || holds(),
          "is-shown": tree.shown() === path(),
          "is-drop": isFolder() && props.dropAt() === path(),
        }}
        data-folder={isFolder() ? path() : props.path}
        style={{ "padding-left": `${props.depth * INDENT_PX}px` }}
        onContextMenu={(event) => {
          event.preventDefault();
          const box = event.currentTarget.getBoundingClientRect();
          // The context-menu key gives no pointer position.
          const fromKey = event.clientX === 0 && event.clientY === 0;
          props.menu(path(), isFolder(), fromKey ? { x: box.left + 24, y: box.bottom } : { x: event.clientX, y: event.clientY });
        }}
      >
        <button
          type="button"
          class="host-name"
          aria-expanded={isFolder() ? isOpen() : undefined}
          aria-current={isHere() ? "location" : undefined}
          onClick={() => (isFolder() ? tree.toggle(path()) : tree.show(path()))}
        >
          <span class="host-chevron" classList={{ "is-open": isOpen() }}>
            <Show when={isFolder()}>
              <Icon name="forward" />
            </Show>
          </span>
          <Icon name={isFolder() ? "folder" : "file"} />
          <span class="host-label" data-truncate>
            {props.name}
          </span>
        </button>
        <Show when={isHere() || holds()}>
          <span class="host-dot" title="The command line is here" />
        </Show>
        <Show when={isFolder() && !isHere() && tree.keysTo(path()) !== undefined}>
          <button
            type="button"
            class="host-button host-go"
            tabIndex={-1}
            aria-label={`Go to ${props.name} in the command line`}
            title="Go there in the command line"
            onClick={() => props.go(path())}
          >
            <Icon name="go" />
          </button>
        </Show>
      </div>
      <Show when={isOpen()}>
        <FolderRows tree={tree} dropAt={props.dropAt} go={props.go} menu={props.menu} path={path()} depth={props.depth + 1} />
      </Show>
    </>
  );
}

function Loading(props: { depth: number }) {
  return (
    <div class="host-loading" aria-busy="true" aria-label="Reading the folder" style={{ "padding-left": `${8 + props.depth * INDENT_PX}px` }}>
      <For each={props.depth === 0 ? ["52%", "38%", "60%", "44%"] : ["46%"]}>
        {(width) => <Skeleton width={width} height="12px" />}
      </For>
    </div>
  );
}
