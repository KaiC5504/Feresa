import { createEffect, createSignal, on, Show } from "solid-js";
import { useConnection } from "../client/connection";
import { Composer, type ComposerStore, type Shown } from "../chat/Composer";
import { ChatIcon } from "../chat/icons";
import { latestMeta } from "../chat/metaCache";
import { IssueMark, PullMark } from "../drafts/icons";
import { startText, withSkill } from "../github/links";
import type { AgentKind } from "../protocol/AgentKind";
import type { FileAttachment } from "../protocol/FileAttachment";
import type { GithubKind } from "../protocol/GithubKind";
import type { GithubLink } from "../protocol/GithubLink";
import type { ImageInput } from "../protocol/ImageInput";
import type { Project } from "../protocol/Project";
import type { ThreadMeta } from "../protocol/ThreadMeta";
import { Constellation } from "../ui/Constellation";
import "./StartPage.css";

export const AGENT_KEY = "feresa.newSession.agent";
export const WORKTREE_KEY = "feresa.newSession.worktree";

export type Start = {
  agent: AgentKind;
  worktree: boolean;
  text: string;
  images: ImageInput[];
  mentions: string[];
  attachments?: FileAttachment[];
  /** The message as the box showed it, for handing back if it fails. */
  shown?: Shown;
  model?: string;
  effort?: string;
  mode?: string;
  /** The issue or pull request the session starts from; `session.create` takes it as is. */
  from?: GithubLink;
  /** The pickers as the page showed them. */
  meta?: ThreadMeta;
};

const READY: Record<string, AgentKind> = { claude: "claude" };

/** Where the start page keeps what is typed, per project and per issue or pull request it starts from. */
export const startDraftKey = (projectId: string, from?: GithubLink) =>
  from === undefined ? `feresa.newSession.draft.${projectId}` : `feresa.newSession.draft.${projectId}.${from.kind}-${from.number}`;

function remembered(key: string) {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

function remember(key: string, value: string) {
  try {
    localStorage.setItem(key, value);
  } catch {
    // A blocked storage forgets the pick; the page still works.
  }
}

const kindWords: Record<GithubKind, string> = { issue: "issue", pull: "pull request" };

/** The agent the start page opens with: the last one picked. */
export const pickedAgent = (): AgentKind => READY[remembered(AGENT_KEY) ?? ""] ?? "claude";

/**
 * A new session before it exists: nothing is made until the first message is sent. Started `from` an
 * issue or pull request, it always gets a worktree and its message box opens with the work to do.
 */
export function StartPage(props: {
  project: Project;
  from?: GithubLink;
  /** Changes each time a project's start settings are saved. */
  settingsSaved?: number;
  onStart(start: Start): void;
  onLeave(): void;
}) {
  const conn = useConnection();
  const from = props.from;
  const draftKey = startDraftKey(props.project.id, from);
  const filledKey = `${draftKey}.filled`;
  if (from !== undefined && remembered(draftKey) === null) remember(draftKey, startText(from));
  const [branch, setBranch] = createSignal(from?.kind === "issue" ? `issue-${from.number}` : undefined);
  if (from?.kind === "pull") {
    const owner = props.project.github?.owner.toLowerCase();
    conn
      .request("github.pull", { project_id: props.project.id, number: from.number })
      .then(
        (pull) =>
          setBranch(
            pull.head_owner === undefined || pull.head_owner.toLowerCase() === owner ? pull.head : `pr-${from.number}`,
          ),
        // The chip only previews the branch; the core picks it when the session is made.
        () => {},
      );
  }
  const [agent, setAgent] = createSignal<AgentKind>(pickedAgent());
  const [worktree, setWorktree] = createSignal(remembered(WORKTREE_KEY) === "true");
  // Picks stay on the page and go to the chat once it exists.
  const [meta, setMeta] = createSignal(latestMeta());
  const [redraft, setRedraft] = createSignal<{ from: string[]; to: string }>();
  conn.request("project.commands", { project_id: props.project.id }).then(
    (slash_commands) => setMeta((now) => ({ ...now, slash_commands })),
    // The picker then says they appear once Claude starts.
    () => {},
  );
  if (from?.kind === "issue") {
    const text = startText(from);
    createEffect(
      on(
        () => props.settingsSaved,
        () =>
          conn.request("project.start_settings", { project_id: props.project.id }).then(
            (settings) => {
              // The draft outlives the page, so one nobody changed may still have an earlier skill.
              const before = remembered(filledKey) ?? text;
              const to = withSkill(text, settings);
              remember(filledKey, to);
              setRedraft({ from: [text, before], to });
            },
            // The message then goes without a skill.
            () => {},
          ),
      ),
    );
  }

  const store: ComposerStore = {
    phase: () => "ready",
    ids: () => [],
    thread: () => undefined,
    meta,
    running: () => false,
    // Files are searched in a session's folder, and there is none yet.
    searchFiles: async () => [],
    workdir: () => props.project.path,
    prewarm() {},
    // The chat shows at once and the page goes; a start that fails brings the message back here.
    async send(text, images, mentions, attachments, shown) {
      const { model, effort, mode } = meta();
      localStorage.removeItem(filledKey);
      props.onStart({
        agent: agent(),
        worktree: from !== undefined || (props.project.is_git && worktree()),
        text,
        images,
        mentions,
        attachments,
        ...(shown === undefined ? {} : { shown }),
        model,
        effort,
        mode,
        meta: meta(),
        ...(from === undefined ? {} : { from }),
      });
    },
    stop: async () => {},
    setModel: async (model, effort) =>
      void setMeta((now) => ({
        ...now,
        model,
        effort: effort ?? now.effort,
        efforts: now.model_efforts?.find((m) => m.model === model)?.efforts ?? now.efforts,
      })),
    setMode: async (mode) => void setMeta((now) => ({ ...now, mode })),
  };

  return (
    <section
      class="start-page"
      aria-label="New session"
      data-drop-zone
      onKeyDown={(event) => {
        if (event.key !== "Escape" || event.defaultPrevented) return;
        event.preventDefault();
        props.onLeave();
      }}
    >
      <div class="start-head">
        <Constellation
          class="start-sky"
          width={420}
          height={96}
          points={[[20, 56], [52, 24], [96, 38], [104, 78], [318, 20], [360, 46], [402, 30], [380, 82]]}
          links={[[0, 1], [1, 2], [2, 3], [4, 5], [5, 6], [5, 7]]}
        />
        <h1 class="start-title">New session</h1>
        <p class="start-project">
          <ChatIcon name="folder" />
          {props.project.name}
        </p>
        <Show when={from}>
          {(link) => (
            <p class="start-from">
              {link().kind === "issue" ? <IssueMark state="open" /> : <PullMark state="open" />}
              <span>{`From ${kindWords[link().kind]} #${link().number} · ${link().title}`}</span>
            </p>
          )}
        </Show>
      </div>
      <Composer
        store={store}
        draftKey={draftKey}
        redraft={redraft()}
        placeholder="Type / for commands"
        where={
          <span class="composer-quiet" title={props.project.path}>
            <ChatIcon name="folder" />
            <span>{props.project.name}</span>
          </span>
        }
        agent={agent()}
        agentPick={{
          ready: Object.values(READY),
          onPick: (picked) => {
            setAgent(picked);
            remember(AGENT_KEY, picked);
          },
        }}
        chipsAfter={
          <Show
            when={from === undefined}
            fallback={
              <button type="button" class="composer-quiet start-worktree" aria-pressed="true" aria-disabled="true">
                <ChatIcon name="branch" />
                <span>{branch() === undefined ? "Worktree" : `Worktree · ${branch()}`}</span>
              </button>
            }
          >
            <Show when={props.project.is_git}>
              <button
                type="button"
                class="composer-quiet start-worktree"
                aria-pressed={worktree()}
                onClick={() => {
                  const on = !worktree();
                  setWorktree(on);
                  remember(WORKTREE_KEY, String(on));
                }}
              >
                <ChatIcon name="branch" />
                <span>Worktree</span>
              </button>
            </Show>
          </Show>
        }
      />
    </section>
  );
}
