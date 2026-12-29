import { createResource, createSignal, For, Match, Show, Switch } from "solid-js";
import { useConnection } from "../client/connection";
import { REREAD_MS } from "../flows/Dialog";
import { ignoredIn, lostIn, nameOf } from "../flows/losses";
import { shownSize } from "../picker/listing";
import { messageOf } from "../state/app";
import { Button } from "../ui/Button";
import "./drafts.css";

/**
 * Folders not known to be the session's, each with what deleting it would lose and its own Delete.
 * They are looked at each time the card shows; the core looks once more before one goes.
 */
export function FolderRows(props: { folders: string[]; threadId: string }) {
  const conn = useConnection();
  const asked = () => ({ thread_id: props.threadId, folders: props.folders });
  const [checks, { refetch }] = createResource(() => conn.request("folder.check", asked()));
  const [sizes] = createResource(() => conn.request("folder.sizes", asked()).catch(() => []));
  const [deleting, setDeleting] = createSignal<readonly string[]>([]);
  const [deleted, setDeleted] = createSignal<readonly string[]>([]);
  const [problems, setProblems] = createSignal<Readonly<Record<string, string>>>({});

  const checkOf = (path: string) =>
    checks.state === "errored" ? undefined : checks.latest?.folders.find((one) => one.path === path);
  const sizeOf = (path: string) => shownSize(sizes()?.find((one) => one.path === path)?.bytes);

  async function remove(path: string) {
    if (deleting().includes(path)) return;
    setDeleting((all) => [...all, path]);
    setProblems(({ [path]: _, ...others }) => others);
    try {
      await conn.request("folder.delete", { thread_id: props.threadId, folder: path, agreed: checks.latest?.id });
      setDeleted((all) => [...all, path]);
    } catch (failure) {
      setProblems((all) => ({ ...all, [path]: messageOf(failure) }));
      // What it would lose may read otherwise now, so a second click must not land at once.
      await Promise.all([refetch(), new Promise((resolve) => setTimeout(resolve, REREAD_MS))]);
    }
    setDeleting((all) => all.filter((one) => one !== path));
  }

  return (
    <>
      <ul class="folder-rows">
        <For each={props.folders}>
          {(path) => {
            const check = () => checkOf(path);
            const justNow = () => deleted().includes(path);
            const gone = () => justNow() || check()?.gone === true;
            const freed = () => (justNow() && sizeOf(path) !== "" ? `, ${sizeOf(path)} freed` : "");
            const lost = () => (check() === undefined ? "" : lostIn(check()!));
            return (
              <li classList={{ "folder-gone": gone() }}>
                <div>
                  <div class="folder-name">{nameOf(path)}</div>
                  <div class="folder-facts">
                    <span class="folder-path">{path}</span>
                    <Show when={!gone()}>
                      <Show when={check()?.whose}>{(whose) => <span>{whose()}</span>}</Show>
                      <Show when={sizeOf(path)}>{(size) => <span>{size()}</span>}</Show>
                      <Show when={check()?.stays}>{(why) => <span class="folder-stays">{why()}</span>}</Show>
                      <Show when={check()?.ignored}>{(names) => <span>{ignoredIn(names())}</span>}</Show>
                      <Show when={lost()}>{(text) => <span class="folder-lost">{text()}</span>}</Show>
                    </Show>
                  </div>
                </div>
                <Switch>
                  <Match when={gone()}>
                    <span class="folder-state">Deleted{freed()}</span>
                  </Match>
                  <Match when={check()?.stays !== undefined}>
                    <span class="folder-state">Stays</span>
                  </Match>
                  <Match when={check() !== undefined}>
                    <span class="folder-delete">
                      <Button
                        size="sm"
                        label={`${lost() ? "Delete anyway" : "Delete"}: ${nameOf(path)}`}
                        disabled={deleting().includes(path)}
                        onClick={() => void remove(path)}
                      >
                        {deleting().includes(path) ? "Deleting…" : lost() ? "Delete anyway" : "Delete"}
                      </Button>
                    </span>
                  </Match>
                </Switch>
                <Show when={problems()[path]}>{(text) => <p class="folder-problem">{text()}</p>}</Show>
              </li>
            );
          }}
        </For>
      </ul>
      <Show when={checks.state === "errored"}>
        <div class="draft-foot in-row">
          <span class="draft-hint">{messageOf(checks.error)}</span>
          <Button size="sm" onClick={() => void refetch()}>
            Check again
          </Button>
        </div>
      </Show>
    </>
  );
}
