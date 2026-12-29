import { createEffect, createMemo, createResource, For, Match, on, Show, Switch } from "solid-js";
import { DiffView } from "../chat/DiffView";
import { useConnection } from "../client/connection";
import type { FileChange } from "../protocol/FileChange";
import type { SkillFile } from "../protocol/SkillFile";
import type { SkillProposal } from "../protocol/SkillProposal";
import { messageOf } from "../state/app";
import { Button } from "../ui/Button";
import type { Sign } from "./findings";

/** More would stall the page; the core's scan names a longer file (`MAX_SHOWN_LINES`). */
const MAX_LINES = 4000;

const changeWord: Record<FileChange, string> = {
  added: "new",
  modified: "changed",
  deleted: "removed",
  renamed: "renamed",
};

export type Spot = { path: string; line?: number };

/** The skill's files beside the picked one, or what an update does to it. */
export function SkillFiles(props: {
  skill: SkillProposal;
  files: SkillFile[];
  signs: Sign[];
  bad: boolean;
  spot: Spot;
  onPick(spot: Spot): void;
}) {
  const conn = useConnection();
  let source!: HTMLDivElement;
  const [shown, { refetch }] = createResource(
    () => props.spot.path,
    (path) => conn.request("skill.file", { skill_id: props.skill.id, path }).then((file) => ({ ...file, path })),
  );
  const ready = () => (shown.state === "ready" ? shown() : undefined);
  const text = createMemo(() => {
    const now = ready()?.text;
    if (now === undefined) return undefined;
    const lines = now.split(/\r?\n/);
    if (lines.length > 1 && lines.at(-1) === "") lines.pop();
    return { lines: lines.slice(0, MAX_LINES), cut: ready()!.truncated || lines.length > MAX_LINES };
  });
  const marked = createMemo(
    () => new Set(props.signs.flatMap((sign) => (sign.file === props.spot.path && sign.line ? [sign.line] : []))),
  );
  const flagged = (path: string) => props.signs.some((sign) => sign.file === path);

  createEffect(
    on([ready, () => props.spot], ([file, spot]) => {
      if (file?.path !== spot.path) return;
      const number =
        spot.line === undefined
          ? undefined
          : [...source.querySelectorAll<HTMLElement>(".skill-num, .diff-num:nth-child(2)")].find(
              (cell) => cell.textContent === String(spot.line),
            );
      const line = number?.parentElement;
      source.scrollTop = line == null ? 0 : line.offsetTop - source.offsetTop - source.clientHeight / 3;
    }),
  );

  return (
    <div class="skill-files">
      <ul class="skill-tree" aria-label="Files">
        <For each={props.files}>
          {(file) => (
            <li>
              <button
                type="button"
                class="ui-row"
                aria-pressed={file.path === props.spot.path}
                title={file.path}
                onClick={() => props.onPick({ path: file.path })}
              >
                <span class="ui-cut ui-grow">{file.path}</span>
                <Show when={file.change}>{(change) => <span class="skill-change">{changeWord[change()]}</span>}</Show>
                <Show when={flagged(file.path)}>
                  <span class="skill-dot" classList={{ "skill-dot-bad": props.bad }} role="img" aria-label="Has a finding" />
                </Show>
              </button>
            </li>
          )}
        </For>
      </ul>
      <div class="skill-source" ref={source} tabindex="0" role="region" aria-label={props.spot.path}>
        <Switch>
          <Match when={shown.state === "errored"}>
            <div class="skill-none">
              <p>{messageOf(shown.error)}</p>
              <Button size="sm" onClick={() => void refetch()}>
                Retry
              </Button>
            </div>
          </Match>
          <Match when={ready()?.diff?.hunks.length}>
            <DiffView files={[ready()!.diff!]} maxLines={MAX_LINES} cutText="The rest of this change is too long to show here." />
          </Match>
          <Match when={text()}>
            {(file) => (
              <>
                <For each={file().lines}>
                  {(line, i) => (
                    <div class="skill-line" classList={{ "skill-hit": marked().has(i() + 1), "skill-hit-bad": props.bad }}>
                      <span class="skill-num">{i() + 1}</span>
                      <span>{line}</span>
                    </div>
                  )}
                </For>
                <Show when={file().cut}>
                  <p class="skill-none">The rest of this file is too long to show here.</p>
                </Show>
              </>
            )}
          </Match>
          <Match when={ready()}>
            <p class="skill-none">This file is not text, so it cannot be shown.</p>
          </Match>
        </Switch>
      </div>
    </div>
  );
}
