import { createEffect, createMemo, createSignal, createUniqueId, on, onCleanup, Show } from "solid-js";
import { useConnection } from "../client/connection";
import { Composer, type ComposerStore, type Shown } from "../chat/Composer";
import { ChatIcon } from "../chat/icons";
import { latestMeta } from "../chat/metaCache";
import { Menu } from "../chat/pickers/Menu";
import type { Afar } from "../devices/hub";
import { type Look, type Source, sourcesFor, type StartOn } from "../devices/startOn";
import { megabytes } from "../devices/words";
import { IssueMark, PullMark } from "../drafts/icons";
import { isLocal, startText, withSkill } from "../github/links";
import type { AgentKind } from "../protocol/AgentKind";
import type { DeviceKind } from "../protocol/DeviceKind";
import type { FileAttachment } from "../protocol/FileAttachment";
import type { GithubKind } from "../protocol/GithubKind";
import type { GithubLink } from "../protocol/GithubLink";
import type { ImageInput } from "../protocol/ImageInput";
import type { Project } from "../protocol/Project";
import type { ThreadMeta } from "../protocol/ThreadMeta";
import { messageOf } from "../state/app";
import { Button } from "../ui/Button";
import { Constellation } from "../ui/Constellation";
import { Icon } from "../ui/Icon";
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
  /** The other device it starts on. */
  on?: StartOn;
};

/** The devices a new session can start on. */
export type StartDevices = {
  /** What this device is. */
  kind: DeviceKind;
  /** The paired ones. */
  others: Afar[];
  /** The project is only on this one of them. */
  only?: string;
  /** The one the page opens with, when that is not this device. */
  first?: string;
  look(deviceId: string): Promise<Look>;
};

const HERE = "here";

const READY: Record<string, AgentKind> = { claude: "claude" };

/** Where the start page keeps what is typed, per project and per issue or pull request it starts from. */
export const startDraftKey = (projectId: string, from?: GithubLink) =>
  from === undefined ? `feresa.newSession.draft.${projectId}` : `feresa.newSession.draft.${projectId}.${isLocal(from) ? "local-" : ""}${from.kind}-${from.number}`;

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
  devices?: StartDevices;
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

  const [deviceId, setDeviceId] = createSignal(props.devices?.only ?? props.devices?.first);
  const device = createMemo(() => props.devices?.others.find((it) => it.id === deviceId()));
  const [look, setLook] = createSignal<Look>();
  const [unanswered, setUnanswered] = createSignal<string>();
  const [picked, setPicked] = createSignal<Source>();
  const [folder, setFolder] = createSignal("");
  const [agreed, setAgreed] = createSignal(false);
  const folderId = createUniqueId();
  // The device is told of anew with every change of its sessions, which must not undo the picks.
  const reached = createMemo(() => device()?.id);
  const away = createMemo(() => device()?.away);
  createEffect(
    on(reached, () => {
      setPicked();
      setFolder("");
      setAgreed(false);
    }),
  );
  createEffect(
    on([reached, away], ([id, away]) => {
      setLook();
      setUnanswered();
      if (id === undefined || away !== undefined) return;
      let left = false;
      onCleanup(() => (left = true));
      props.devices!.look(id).then(
        (found) => {
          if (left) return;
          setFolder((typed) => typed || (found.missing?.folder ?? ""));
          setLook(found);
        },
        (error: unknown) => !left && setUnanswered(messageOf(error)),
      );
    }),
  );
  const inWorktree = () => props.project.is_git && (from !== undefined || worktree());
  const sources = createMemo(() => {
    const [found, there] = [look(), device()];
    if (found === undefined || there === undefined) return [];
    return sourcesFor(found, { device: there.name, worktree: inWorktree(), linked: from !== undefined });
  });
  const source = () => sources().find((it) => it.id === picked()) ?? sources()[0];
  /** Why nothing can start on the device now. */
  const refused = () => {
    const there = device();
    if (there === undefined) return undefined;
    if (props.devices?.only === undefined && from !== undefined && isLocal(from)) return "This issue is kept only on this PC.";
    const why = there.away ?? unanswered() ?? look()?.problem;
    return why?.replace(/\.?$/, ".");
  };
  const missing = () => (refused() === undefined ? look()?.missing : undefined);
  const unsettled = () => missing() !== undefined && (!agreed() || folder().trim() === "");
  const waits = () => device() !== undefined && (look() === undefined || refused() !== undefined || unsettled());
  const startOn = (): StartOn | undefined => {
    const there = device();
    const start = source();
    if (there === undefined || start === undefined) return undefined;
    const sent = missing() === undefined ? {} : { folder: folder().trim() };
    const goes = start.id === "here" || look()?.absent === true;
    return { id: there.id, name: there.name, source: start.id, ...(goes ? { send: sent } : {}) };
  };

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
      const there = startOn();
      if (there !== undefined && attachments?.length)
        throw new Error(`${there.name} cannot read the files on this device. Only pictures can be attached.`);
      const { model, effort, mode } = meta();
      localStorage.removeItem(filledKey);
      props.onStart({
        agent: agent(),
        worktree: inWorktree(),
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
        ...(there === undefined ? {} : { on: there }),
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
        busy={waits()}
        afar={device()?.name}
        where={
          <Show when={props.devices?.others.length ? props.devices : undefined}>
            {(devices) => (
              <>
                <Menu
                  name="Device"
                  quiet
                  label={device()?.name ?? "This PC"}
                  icon={<Icon name={device()?.kind ?? devices().kind} />}
                  groups={[
                    {
                      choices: [
                        ...(devices().only === undefined ? [{ id: HERE, label: "This PC" }] : []),
                        ...devices()
                          .others.filter((it) => devices().only === undefined || it.id === devices().only)
                          .map((it) => ({ id: it.id, label: it.away ?? it.name })),
                      ],
                      current: device()?.id ?? HERE,
                      disabled: devices().others.flatMap((it) => (it.away === undefined ? [] : [it.id])),
                      onPick: (id) => setDeviceId(id === HERE ? undefined : id),
                    },
                  ]}
                />
                <Show when={sources().length > 1 && source()}>
                  {(start) => (
                    <>
                      <span class="composer-where-sep" />
                      <Menu
                        name="Starts from"
                        quiet
                        label={start().label}
                        icon={<ChatIcon name="branch" />}
                        groups={[
                          {
                            label: "Starts from",
                            choices: sources(),
                            current: start().id,
                            onPick: (id) => setPicked(id as Source),
                          },
                        ]}
                      />
                    </>
                  )}
                </Show>
              </>
            )}
          </Show>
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
              <Show when={props.project.is_git}>
                <button type="button" class="composer-quiet start-worktree" aria-pressed="true" aria-disabled="true">
                  <ChatIcon name="branch" />
                  <span>{branch() === undefined ? "Worktree" : `Worktree · ${branch()}`}</span>
                </button>
              </Show>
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
      <Show when={refused()}>{(why) => <p class="start-note" role="status">{why()}</p>}</Show>
      <Show when={missing()}>
        {(project) => (
          <div class="start-send">
            <Icon name={device()?.kind ?? "desktop"} />
            <div class="start-send-words">
              <b>{`${props.project.name} is not on ${device()?.name} yet`}</b>
              <label for={folderId}>{`${megabytes(project().bytes)} MB would go to`}</label>
              <input
                id={folderId}
                class="dialog-input"
                value={folder()}
                disabled={agreed()}
                spellcheck={false}
                onInput={(event) => setFolder(event.currentTarget.value)}
              />
            </div>
            <Button kind={agreed() ? undefined : "primary"} disabled={folder().trim() === ""} onClick={() => setAgreed((on) => !on)}>
              {agreed() ? "Goes along" : "Send it along"}
            </Button>
          </div>
        )}
      </Show>
    </section>
  );
}
