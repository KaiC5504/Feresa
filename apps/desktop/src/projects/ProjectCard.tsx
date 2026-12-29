import { createEffect, createUniqueId, For, on, Show, untrack } from "solid-js";
import { ChatIcon } from "../chat/icons";
import { useConnection } from "../client/connection";
import { useMoves } from "../devices/context";
import "../drafts/drafts.css";
import { ProposalCard, QuietCard } from "../drafts/ProposalCard";
import type { ProjectProposal } from "../protocol/ProjectProposal";
import type { StepStatus } from "../protocol/StepStatus";
import type { Keep } from "../skills/SkillCard";
import { messageOf } from "../state/app";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";
import { useNewProjects } from "./context";
import { proposalsOf } from "./proposalsStore";
import "./projects.css";

const TITLE = "Make this a project";
const FILES_SHOWN = 12;

/** `folder` with the separator its path has. */
function inside(folder: string) {
  const separator = folder.includes("/") && !folder.includes("\\") ? "/" : "\\";
  return folder.replace(/[\\/]+$/, "") + separator;
}

/** The project a chat could become. With no id yet it stands for the `propose_project` call. */
export function ProjectCard(props: {
  proposalId?: string;
  name: string;
  status: StepStatus;
  /** Whether Claude works in the chat, and so may still change its files. */
  running: boolean;
  keep: Keep;
}) {
  const proposals = proposalsOf(useConnection());
  const entry = () => (props.proposalId === undefined ? undefined : proposals.entry(props.proposalId));
  const working = () => props.status === "pending" || props.status === "running";
  const refresh = () => {
    const now = untrack(entry);
    if (now?.state === "ready" && now.value.state === "open") proposals.refresh(now.value.id);
  };
  refresh();
  createEffect(on(() => props.running, (running) => running || refresh(), { defer: true }));

  return (
    <ProposalCard
      mark={<Icon name="folder-plus" />}
      title={props.name}
      kind="Project"
      entry={entry()}
      unmade={working() ? "Getting its card ready…" : "This card was not made"}
      gone="This project's card is no longer kept here"
      onRetry={() => proposals.reload(props.proposalId!)}
    >
      {(proposal) => (
        <Show when={proposal().state === "open"} fallback={<Closed proposal={proposal()} />}>
          <Open proposal={proposal()} keep={props.keep} />
        </Show>
      )}
    </ProposalCard>
  );
}

function Closed(props: { proposal: ProjectProposal }) {
  const projects = useNewProjects();
  const words = () => {
    switch (props.proposal.state) {
      case "dismissed":
        return "Not yet. Ask Claude or press Make it a project when you are ready.";
      case "replaced":
        return "The newer card has the latest name and plan.";
      default:
        return `Created in ${props.proposal.path}`;
    }
  };
  const there = () => {
    const id = props.proposal.project_id;
    return id !== undefined && projects.has(id) ? id : undefined;
  };
  return (
    <QuietCard
      mark={<Icon name="folder-plus" />}
      title={props.proposal.name}
      off={props.proposal.state !== "created"}
      end={
        <Show when={there()}>
          {(id) => (
            <Button size="sm" onClick={() => projects.open(id())}>
              Open
            </Button>
          )}
        </Show>
      }
    >
      <span class="project-words">{words()}</span>
    </QuietCard>
  );
}

function Open(props: { proposal: ProjectProposal; keep: Keep }) {
  const proposals = proposalsOf(useConnection());
  const projects = useNewProjects();
  const moves = useMoves();
  const [name, setName] = props.keep("name", props.proposal.name);
  const [picked, setPicked] = props.keep<string | undefined>("parent", undefined);
  const [git, setGit] = props.keep("git", false);
  const [busy, setBusy] = props.keep<"create" | "dismiss" | undefined>("busy", undefined);
  const [problem, setProblem] = props.keep<string | undefined>("problem", undefined);
  const nameId = createUniqueId();

  const parent = () => picked() ?? props.proposal.parent;
  const live = () => moves.placeOf(props.proposal.thread_id) === undefined;
  const ready = () => name().trim() !== "" && busy() === undefined;
  const more = () => props.proposal.files.length - FILES_SHOWN;
  /** The folders shown to pick from are this device's. */
  const canPick = () => projects.pickParent !== undefined && moves.afar(props.proposal.thread_id) === undefined;

  async function act(kind: "create" | "dismiss", call: () => Promise<unknown>) {
    setBusy(kind);
    setProblem();
    try {
      await call();
    } catch (error) {
      setProblem(messageOf(error));
    } finally {
      setBusy();
    }
  }

  function create() {
    if (!ready()) return;
    void act("create", async () =>
      projects.made(
        await proposals.create({ proposal_id: props.proposal.id, name: name().trim(), parent: parent(), git: git() }),
      ),
    );
  }

  async function change() {
    const folder = await projects.pickParent?.();
    if (folder !== undefined) setPicked(folder);
  }

  return (
    <div class="draft-card" role="group" aria-label={TITLE}>
      <div class="draft-head">
        <Icon name="folder-plus" />
        <span class="draft-title">{TITLE}</span>
        <Show when={live()}>
          <span class="draft-acts">
            <Button
              kind="ghost"
              size="sm"
              disabled={busy() !== undefined}
              onClick={() => void act("dismiss", () => proposals.dismiss(props.proposal.id))}
            >
              Not yet
            </Button>
            <Button kind="primary" size="sm" disabled={!ready()} onClick={create}>
              {busy() === "create" ? "Creating…" : "Create project"}
            </Button>
          </span>
        </Show>
        <span class="draft-meta">Claude wrote the plan. Nothing is made until you press Create.</span>
      </div>
      <div class="draft-body project-fields">
        <label for={nameId}>Name</label>
        <input
          id={nameId}
          class="draft-field"
          autocomplete="off"
          spellcheck={false}
          value={name()}
          disabled={!live() || busy() === "create"}
          onInput={(event) => setName(event.currentTarget.value)}
          onKeyDown={(event) => event.key === "Enter" && !event.isComposing && create()}
        />
        <span>Goes in</span>
        <div class="project-place ui-row">
          <span class="project-path">
            {inside(parent())}
            <b>{name().trim()}</b>
          </span>
          <Show when={live() && canPick()}>
            <Button kind="ghost" size="sm" label="Change the folder it goes in" disabled={busy() !== undefined} onClick={() => void change()}>
              Change
            </Button>
          </Show>
        </div>
        <Show when={props.proposal.files.length > 0}>
          <span>Comes along</span>
          <ul class="project-files">
            <For each={props.proposal.files.slice(0, FILES_SHOWN)}>
              {(file) => (
                <li class="ui-row">
                  <ChatIcon name={file.endsWith("/") ? "folder" : "file"} />
                  <span class="ui-cut">{file.replace(/\/$/, "")}</span>
                </li>
              )}
            </For>
            <Show when={more() > 0}>
              <li class="ui-row">{`${more()} more`}</li>
            </Show>
          </ul>
        </Show>
        <span>Git</span>
        <label class="project-git ui-row">
          <input
            type="checkbox"
            checked={git()}
            disabled={!live() || busy() === "create"}
            onChange={(event) => setGit(event.currentTarget.checked)}
          />
          Make it a git repository
        </label>
      </div>
      <Show when={problem()}>{(text) => <p class="draft-problem" role="alert">{text()}</p>}</Show>
    </div>
  );
}
