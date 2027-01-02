import { createSignal } from "solid-js";
import { addRead } from "../chat/news";
import { fakeCode } from "../dev/fakeCode";
import type { Bookmark } from "../protocol/Bookmark";
import type { Changes } from "../protocol/Changes";
import type { CheckedDevice } from "../protocol/CheckedDevice";
import type { DeviceCheckUp } from "../protocol/DeviceCheckUp";
import type { DeviceFolders } from "../protocol/DeviceFolders";
import type { Devices } from "../protocol/Devices";
import type { FilesSent } from "../protocol/FilesSent";
import type { FilesSentState } from "../protocol/FilesSentState";
import type { DefaultBranch } from "../protocol/DefaultBranch";
import type { DefaultBranches } from "../protocol/DefaultBranches";
import type { LocalFiles } from "../protocol/LocalFiles";
import type { DeviceTask } from "../protocol/DeviceTask";
import type { DeviceTasks } from "../protocol/DeviceTasks";
import type { DownloadRecord } from "../protocol/DownloadRecord";
import type { FileDiff } from "../protocol/FileDiff";
import type { FolderEntry } from "../protocol/FolderEntry";
import type { ForkCheck } from "../protocol/ForkCheck";
import type { FoundDevice } from "../protocol/FoundDevice";
import type { GithubAround } from "../protocol/GithubAround";
import type { GithubChange } from "../protocol/GithubChange";
import type { GithubCounts } from "../protocol/GithubCounts";
import type { GithubEvent } from "../protocol/GithubEvent";
import type { GithubEventKind } from "../protocol/GithubEventKind";
import type { GithubIssue } from "../protocol/GithubIssue";
import type { GithubKind } from "../protocol/GithubKind";
import type { GithubLink } from "../protocol/GithubLink";
import type { GithubMeta } from "../protocol/GithubMeta";
import type { GithubPage } from "../protocol/GithubPage";
import type { GithubPull } from "../protocol/GithubPull";
import type { GithubStatus } from "../protocol/GithubStatus";
import type { GithubSummary } from "../protocol/GithubSummary";
import type { HeldCheck } from "../protocol/HeldCheck";
import type { ImageInput } from "../protocol/ImageInput";
import type { IssueDraft } from "../protocol/IssueDraft";
import type { Load } from "../protocol/Load";
import type { FolderCheck } from "../protocol/FolderCheck";
import type { MadeCheck } from "../protocol/MadeCheck";
import type { MadeSize } from "../protocol/MadeSize";
import type { Events, Methods } from "../protocol/methods";
import { PROTOCOL_VERSION } from "../protocol/methods";
import type { Move } from "../protocol/Move";
import type { MoveCheck } from "../protocol/MoveCheck";
import type { MovePhase } from "../protocol/MovePhase";
import type { Pairing } from "../protocol/Pairing";
import type { OwnWork } from "../protocol/OwnWork";
import type { PageVisit } from "../protocol/PageVisit";
import type { PairedPhone } from "../protocol/PairedPhone";
import type { PhoneStatus } from "../protocol/PhoneStatus";
import type { PrPreview } from "../protocol/PrPreview";
import type { ProjectCheck } from "../protocol/ProjectCheck";
import type { AfterMerge } from "../protocol/AfterMerge";
import type { AppInstall } from "../protocol/AppInstall";
import type { Landing } from "../protocol/Landing";
import type { ProjectProposal } from "../protocol/ProjectProposal";
import type { ProgramLeft } from "../protocol/ProgramLeft";
import type { Programs } from "../protocol/Programs";
import type { Project } from "../protocol/Project";
import type { ReadMark } from "../protocol/ReadMark";
import type { RewindFiles } from "../protocol/RewindFiles";
import type { Session } from "../protocol/Session";
import type { SessionPlace } from "../protocol/SessionPlace";
import type { SkillFileShown } from "../protocol/SkillFileShown";
import type { SkillLockState } from "../protocol/SkillLockState";
import type { SkillProof } from "../protocol/SkillProof";
import type { SkillProposal } from "../protocol/SkillProposal";
import type { SlashCommand } from "../protocol/SlashCommand";
import type { StartSettings } from "../protocol/StartSettings";
import type { SshEntry } from "../protocol/SshEntry";
import type { Terminal } from "../protocol/Terminal";
import type { Trip } from "../protocol/Trip";
import type { Thread } from "../protocol/Thread";
import type { Item } from "../protocol/Item";
import type { ThreadEvent } from "../protocol/ThreadEvent";
import type { ThreadSnapshot } from "../protocol/ThreadSnapshot";
import type { UntrackedEntry } from "../protocol/UntrackedEntry";
import type { WorkIssue } from "../protocol/WorkIssue";
import type { WorkPick } from "../protocol/WorkPick";
import type { WorkThrough } from "../protocol/WorkThrough";
import type { WorktreeCheck } from "../protocol/WorktreeCheck";
import { firstPosition, groupOf, reorder } from "../state/order";
import { markHere } from "../state/sessions";
import { type Connection, RpcFailure } from "./connection";
import { applied } from "../github/applied";
import { createFakeLocalIssues, refuseChange } from "./fakeLocalIssues";
import { createFakeOutside, outsideRow } from "./fakeOutside";

export type FakeConnection = Connection & {
  /** Delivers on a microtask, as a frame from the socket would; `thread.event` only for opened threads. */
  emit<E extends keyof Events>(event: E, data: Events[E]): void;
  calls: { method: string; params: unknown }[];
  /** Threads whose events this connection receives: opened and not closed since. */
  subscribed: ReadonlySet<string>;
  /** As if a program changed the file, or deleted it. */
  changeFile(path: string, text: string | undefined): void;
  setState(state: "connecting" | "open" | "closed"): void;
  /** An iPhone scans the code on screen; without one open, nothing happens. */
  phoneScans(name?: string): void;
};

/** What the fake core knows of GitHub; one repository stands for every project's. */
export type FakeGithub = {
  status?: GithubStatus;
  counts?: GithubCounts;
  meta?: GithubMeta;
  pages?: Partial<Record<GithubKind, GithubSummary[]>>;
  issues?: Record<number, GithubIssue>;
  pulls?: Record<number, GithubPull>;
  files?: Record<number, FileDiff[]>;
  /** What `github.pr_preview` reports per session. */
  previews?: Record<string, PrPreview>;
  /** The copies the core kept of earlier answers, which `cached: true` asks for; none unless given. */
  kept?: {
    pages?: Partial<Record<GithubKind, GithubPage>>;
    issues?: Record<number, GithubIssue>;
    pulls?: Record<number, GithubPull>;
    files?: Record<number, FileDiff[]>;
  };
};

/** The PIN that approves a skill while none was set here. */
export const FAKE_PIN = "246810";
const PIN_TRIES = 3;
const PAGE = 30;
const CODE_MS = 5 * 60_000;

/** How long each phase of a move, the other device's yes while pairing, or a step of Claude picking issues takes. */
const STEP_MS = 600;
/** How long the separate Claude reads a held command. */
const HELD_CHECK_MS = 1500;
/** The other device's disk. */
const THERE = "C:\\Users\\laptop";
const FOLDERS_THERE: Record<string, string[]> = {
  "C:\\": ["Users"],
  "C:\\Users": ["laptop"],
  [THERE]: ["Desktop", "Documents", "Downloads"],
  [`${THERE}\\Desktop`]: [],
  [`${THERE}\\Documents`]: ["Invoices", "Plans"],
  [`${THERE}\\Documents\\Invoices`]: [],
  [`${THERE}\\Documents\\Plans`]: [],
  [`${THERE}\\Downloads`]: ["Fonts"],
  [`${THERE}\\Downloads\\Fonts`]: [],
};
const PLACES_THERE: DeviceFolders["places"] = [
  { kind: "home", path: THERE },
  { kind: "desktop", path: `${THERE}\\Desktop` },
  { kind: "documents", path: `${THERE}\\Documents` },
  { kind: "downloads", path: `${THERE}\\Downloads` },
];

const MOVE_BYTES = 120_000_000;
const MOVE_PHASES: MovePhase[] = [
  { type: "closing" },
  ...[0, 0.35, 0.7, 1].map((part) => ({ type: "sending" as const, sent: part * MOVE_BYTES, total: MOVE_BYTES })),
  { type: "starting" },
  { type: "handing_over" },
  { type: "done" },
];

const FOUND: FoundDevice = { id: "c3d7".repeat(16), name: "Desk" };

/** A prompt as a host's bash gives it, with what Feresa has it say first. */
const hostPrompt = (folder: string, host: string) =>
  `\u001b]6973;cwd=${folder}\u0007\u001b[32mme@${host}\u001b[0m:\u001b[34m${folder.replace("/home/me", "~")}\u001b[0m$ `;
/** Stands for the hash of what a file holds. */
const versionOf = (text: string) => `v:${text}`;

type Answers = { [M in keyof Methods]?: (params: Methods[M]["params"]) => Methods[M]["result"] };

export function createFakeConnection(seed: {
  projects: Project[];
  sessions: Session[];
  threads: Thread[];
  snapshots: Record<string, ThreadSnapshot>;
  terminals?: Terminal[];
  /** The SSH hosts, and the files of each by path; the home folder is `/home/me`. */
  ssh?: { hosts: string[]; files: Record<string, string> };
  files?: string[];
  /** What those files hold; one without an entry is empty, and one that starts with `data:` is a picture. */
  fileTexts?: Record<string, string>;
  /** Folders and files git ignores, which `files.search` leaves out. */
  ignored?: string[];
  /** What `project.commands` answers per project; none unless given. */
  commands?: Record<string, SlashCommand[]>;
  /** What git does not track, per project and then per folder of it; `""` is its own. */
  untracked?: Record<string, Record<string, UntrackedEntry[]>>;
  images?: Record<string, ImageInput>;
  /** What `github.image` answers with `full`; the page's copy otherwise. */
  fullImages?: Record<string, ImageInput>;
  /** What `session.delete_check` reports per session; a worktree Feresa made otherwise has nothing to lose. */
  deleteChecks?: Record<string, WorktreeCheck>;
  /** What going back to before each message would do to the files; none changed otherwise. */
  rewinds?: Record<string, RewindFiles>;
  /** What `thread.fork_check` answers. */
  fork?: ForkCheck;
  /** What each session made besides its own worktree, and what `session.made_sizes` answers. */
  made?: Record<string, MadeCheck[]>;
  madeSizes?: Record<string, MadeSize[]>;
  /** The unsaved work in the temp files of each project's sessions. */
  projectTemps?: Record<string, MadeCheck[]>;
  /** The folders a card can ask to delete, and the sizes `folder.sizes` answers. */
  folders?: FolderCheck[];
  folderSizes?: MadeSize[];
  /** What `changes.list` reports per session, and `changes.diff` per path. */
  changes?: Record<string, Changes>;
  diffs?: Record<string, FileDiff>;
  /** What `session.move_check` reports per session, to a device that is on; nothing in the way unless given. */
  moveChecks?: Record<string, MoveCheck>;
  /** What `project.own_work` answers per project; nothing beyond GitHub's newest unless given. */
  ownWork?: Record<string, OwnWork>;
  /** What `device.check_project` answers per project; nothing in the way unless given. */
  projectChecks?: Record<string, ProjectCheck>;
  /** Where the ids it gives start, for two fakes in one window. */
  firstId?: number;
  /** This device and what it is paired with; a laptop that is on and a Mac mini that is off unless given. */
  devices?: Devices;
  /** What a check of each device comes to; nothing is known of one that is not among them. */
  checkUps?: DeviceCheckUp[];
  /** What `device.local_files` answers per project; nothing to send unless given. */
  localFiles?: Record<string, LocalFiles>;
  /** What `device.default_branch` answers per project; the same everywhere unless given. */
  defaultBranches?: Record<string, DefaultBranches>;
  /** The moves the core already knows of. */
  moves?: Move[];
  /** GitHub as every project with a remote there sees it; one without has only `localIssues`. */
  github?: FakeGithub;
  /** The issues Feresa keeps itself, per project. */
  localIssues?: Record<string, GithubIssue[]>;
  drafts?: IssueDraft[];
  skills?: SkillProposal[];
  /** How skills are approved, `FAKE_PIN` with a PIN; not set up yet unless given. */
  skillLock?: SkillProof | "unset" | "absent";
  /** The projects Claude proposed in the chats without one. */
  proposals?: ProjectProposal[];
  /** The pull requests that wait for their checks. */
  landings?: Landing[];
  /** What the command after a merge has printed, whichever session asks. */
  landingOutput?: string[];
  /** The commands Claude suggested to run after a merge. */
  afterMerges?: AfterMerge[];
  /** How a project's own code has its iPhone app installed. */
  namedInstalls?: Record<string, AppInstall>;
  /** What `skill.file` answers per path. */
  skillFiles?: Record<string, SkillFileShown>;
  /** What the core kept of the browser's pages; `visits` counts as one unless given. */
  browser?: { history?: (PageVisit & { visits?: number })[]; bookmarks?: Bookmark[]; downloads?: DownloadRecord[] };
  phone?: Partial<PhoneStatus>;
  /** What `load.watch` answers; nothing read yet unless given. */
  load?: Load;
  /** What each chat has running; `left` of a program is what a stop of it does not end. */
  programs?: Record<string, Programs>;
  /** What `trips.list` answers; `trips.install` puts in place what has an `install`. */
  trips?: Trip[];
  programsLeft?: Record<string, ProgramLeft[]>;
  /** What Claude works through already; nothing unless given. */
  workThroughs?: WorkThrough[];
  /** What runs between this device and the others; nothing unless given. */
  deviceTasks?: DeviceTasks;
}): FakeConnection {
  const changes = { ...seed.changes };
  const files = new Map([...(seed.files ?? []), ...(seed.ignored ?? [])].map((path) => [path, seed.fileTexts?.[path] ?? ""]));
  /** The file as it is spelled, from the session's folder or absolute. */
  const fileNamed = (sessionId: string, path: string) => {
    const root = sessions.find((s) => s.id === sessionId);
    const plain = (text: string) => text.replace(/\\/g, "/").toLowerCase();
    const folder = `${plain(root?.works_in ?? root?.workdir ?? "")}/`;
    const wanted = plain(path).startsWith(folder) ? plain(path).slice(folder.length) : plain(path);
    return [...files.keys()].find((file) => file.toLowerCase() === wanted);
  };
  let projects = [...seed.projects];
  let deviceTasks: DeviceTasks = seed.deviceTasks ?? { devices: [], helping: [] };
  /** An empty command in `app_install` is an install the owner turned off. */
  const startSettings = new Map<string, { skill?: string; files: string[]; after_merge?: string; after_merge_about?: string; app_install?: AppInstall }>();
  const keptSettings = (id: string) =>
    startSettings.get(id) ?? { skill: "efficient", files: ["CLAUDE.md", "CLAUDE.local.md", ".claude/"] };
  const startSettingsOf = (id: string): StartSettings => {
    if (!projects.some((p) => p.id === id)) throw new RpcFailure("not_found", "That project is not in Feresa.");
    const kept = keptSettings(id);
    const { app_install: own, ...rest } = kept;
    const found = own === undefined ? seed.namedInstalls?.[id] : undefined;
    return {
      ...rest,
      skill_ready: (seed.commands?.[id] ?? []).some((command) => command.name === kept.skill),
      ...(own?.command ? { app_install: own } : {}),
      ...(found ? { app_install: found, app_install_found: true } : {}),
    };
  };
  const programs = structuredClone(seed.programs ?? {});
  let trips = seed.trips ?? [];
  let tripsByItself = false;
  const deletedFolders = new Set<string>();
  let sessions = [...seed.sessions];
  let threads = [...seed.threads];
  const snapshots = { ...seed.snapshots };
  let terminals = [...(seed.terminals ?? [])];
  const hostFiles = { ...seed.ssh?.files };
  /** Each terminal's output so far, which an attach returns. */
  const scrollback: Record<string, string> = {};
  const subscribed = new Set<string>();
  const github = structuredClone(seed.github ?? {});
  const pages: Record<GithubKind, GithubSummary[]> = {
    issue: [...(github.pages?.issue ?? [])],
    pull: [...(github.pages?.pull ?? [])],
  };
  let drafts = [...(seed.drafts ?? [])];
  let skills = [...(seed.skills ?? [])];
  let skillLock: SkillLockState = { here: seed.skillLock !== "absent" };
  if (seed.skillLock === "pin" || seed.skillLock === "button") skillLock.proof = seed.skillLock;
  let skillPin = FAKE_PIN;
  let pinTries = PIN_TRIES;
  let proposals = [...(seed.proposals ?? [])];
  let works = [...(seed.workThroughs ?? [])];
  let landings = [...(seed.landings ?? [])];
  let afterMerges = [...(seed.afterMerges ?? [])];
  let localFiles = { ...seed.localFiles };
  let defaultBranches = { ...seed.defaultBranches };
  let devices: Devices = seed.devices ?? {
    name: "PC",
    kind: "desktop",
    linked: true,
    addresses: ["192.168.1.20:51820"],
    runs_folder: "C:\\Users\\kai\\AppData\\Local\\Feresa\\runs",
    devices: [
      { id: "5f0c".repeat(16), name: "Laptop", kind: "laptop", online: true },
      { id: "a91e".repeat(16), name: "Mac mini", kind: "desktop", online: false, last_seen_ms: Date.now() - 86_400_000 },
    ],
  };
  /** The latest move of each session. */
  let moves: Move[] = [...(seed.moves ?? [])];
  let pageVisits = (seed.browser?.history ?? []).map((v) => ({ ...v, visits: v.visits ?? 1 }));
  let bookmarks = [...(seed.browser?.bookmarks ?? [])];
  let downloads = [...(seed.browser?.downloads ?? [])];
  let phone: PhoneStatus = { phones: [], ...structuredClone(seed.phone) };
  let nextId = seed.firstId ?? 1;
  const calls: FakeConnection["calls"] = [];
  // One entry per registration, so the same handler registered twice is two subscriptions.
  const listeners = new Map<keyof Events, Set<{ handler: (data: never) => void }>>();
  const [state, setState] = createSignal<"connecting" | "open" | "closed">("open");

  function emit<E extends keyof Events>(event: E, data: Events[E]) {
    if (event === "terminal.output") {
      const { terminal_id, data: text } = data as Events["terminal.output"];
      scrollback[terminal_id] = (scrollback[terminal_id] ?? "") + text;
    }
    if (event === "thread.event" && !subscribed.has((data as Events["thread.event"]).thread_id)) return;
    // Every entry in the set for `event` was registered by `on` with that same event.
    for (const { handler } of [...(listeners.get(event) ?? [])]) {
      // Each on its own microtask, so one throwing handler does not stop the rest.
      queueMicrotask(() => (handler as (data: Events[E]) => void)(structuredClone(data)));
    }
  }

  // The core broadcasts every change to every connection, the one that asked included.
  /** The items a rewind took away, by chat. */
  const rewound = new Map<string, Item[]>();

  function fromItem(threadId: string, itemId: string): Item[] {
    const items = snapshots[threadId]?.items ?? [];
    const at = items.findIndex((item) => item.id === itemId);
    if (at === -1) throw new RpcFailure("not_found", "That message is not in the chat any more.");
    return items.slice(at);
  }

  function happens(threadId: string, event: ThreadEvent) {
    const now = snapshots[threadId]!;
    const next = { ...now, seq: now.seq + 1 };
    if (event.type === "removed") next.items = now.items.filter((item) => item.id !== event.item_id);
    else if (event.type === "upsert") {
      const known = now.items.some((item) => item.id === event.item.id);
      next.items = known ? now.items.map((item) => (item.id === event.item.id ? event.item : item)) : [...now.items, event.item];
    }
    else if (event.type === "meta") next.meta = event.meta;
    next.total_items = next.first_index + next.items.length;
    snapshots[threadId] = next;
    emit("thread.event", { thread_id: threadId, seq: next.seq, event });
  }

  function changed<E extends keyof Events>(event: E, data: Events[E]): Events[E] {
    emit(event, data);
    return data;
  }

  function markRead(threadId: string, more: ReadMark) {
    const snapshot = snapshots[threadId];
    const found = threads.find((t) => t.id === threadId) ?? snapshot?.thread;
    const read = snapshot?.thread.read ?? found?.read;
    if (found === undefined || read === undefined) return;
    const now = { ...found, read: addRead(read, more) };
    threads = threads.map((t) => (t.id === threadId ? now : t));
    if (snapshot !== undefined) snapshots[threadId] = { ...snapshot, thread: { ...snapshot.thread, read: now.read } };
    changed("thread.changed", now);
  }

  const terminalNamed = (id: string) => {
    const found = terminals.find((t) => t.id === id);
    if (found === undefined) throw new RpcFailure("not_found", "That terminal does not exist.");
    return found;
  };

  // As in the core, a session is unread while any of its chats is.
  const withUnread = (session: Session): Session => ({
    ...session,
    unread: threads.some((t) => t.session_id === session.id && t.unread),
  });

  const sessionNamed = (id: string) => {
    const found = sessions.find((s) => s.id === id);
    if (found === undefined) throw new RpcFailure("not_found", "That session does not exist.");
    return found;
  };

  const firstChat = (sessionId: string) => threads.find((t) => t.session_id === sessionId);

  const setChatTitle = (thread: Thread, title: string) => {
    const renamed = { ...thread, title };
    threads = threads.map((t) => (t.id === thread.id ? renamed : t));
    return changed("thread.changed", renamed);
  };

  /** Whether github.* answers with the project's own issues, as the core does without a remote. */
  const keptHere = (projectId: string) => projects.some((p) => p.id === projectId && p.github === undefined);
  const own = createFakeLocalIssues(
    seed.localIssues ?? {},
    (project_id, number) => changed("local_issues.changed", { project_id, number }),
    () => `fake-comment-${nextId++}`,
  );
  const ownCounts = (projectId: string): GithubCounts => ({
    issues: own.summaries(projectId).filter((s) => s.state === "open").length,
    pulls: 0,
  });

  const viewer = () => github.meta?.viewer ?? github.status?.login ?? "octocat";
  const keptOr = <T,>(kept: T | undefined): T => {
    if (kept === undefined) throw new RpcFailure("not_found", "Feresa has kept no copy of this yet.");
    return kept;
  };

  const repoUrl = (projectId: string) => {
    const repo = projects.find((p) => p.id === projectId)?.github;
    return `https://github.com/${repo?.owner ?? "owner"}/${repo?.repo ?? "repo"}`;
  };

  const summaryOf = (kind: GithubKind, number: number) => {
    const found =
      pages[kind].find((s) => s.number === number) ??
      (kind === "issue" ? github.issues?.[number]?.summary : github.pulls?.[number]?.summary);
    if (found === undefined) throw new RpcFailure("not_found", `#${number} is not on GitHub.`);
    return found;
  };

  const replaceSummary = (summary: GithubSummary) => {
    pages[summary.kind] = pages[summary.kind].map((s) => (s.number === summary.number ? summary : s));
    const item = summary.kind === "issue" ? github.issues?.[summary.number] : github.pulls?.[summary.number];
    if (item !== undefined) item.summary = summary;
  };

  /** One page of what a list asks for, of `items`. */
  const pageOf = (items: GithubSummary[], { closed, query, cursor, priority_first }: Omit<Methods["github.list"]["params"], "project_id" | "kind" | "cached">) => {
    const labels = [...query.matchAll(/label:(?:"([^"]*)"|(\S+))/g)].map((m) => m[1] ?? m[2]);
    const words = query
      .replaceAll(/\w+:"[^"]*"/g, "")
      .toLowerCase()
      .split(/\s+/)
      .filter((w) => w !== "" && !w.includes(":"));
    const since = Date.parse(/updated:>=(\S+)/.exec(query)?.[1] ?? "");
    const matching = items.filter(
      (s) =>
        (s.state === "open") !== closed &&
        !(s.updated_ms < since) &&
        words.every((w) => s.title.toLowerCase().includes(w)) &&
        labels.every((name) => s.labels.some((label) => label.name === name)),
    );
    const rank = (s: GithubSummary) => {
      const at = ["priority: high", "priority: medium", "priority: low"].findIndex((p) => s.labels.some((l) => l.name === p));
      return at === -1 ? 3 : at;
    };
    if (priority_first) matching.sort((a, b) => rank(a) - rank(b));
    const from = cursor === undefined ? 0 : Number(cursor);
    const next = from + PAGE;
    return {
      items: matching.slice(from, next),
      total: matching.length,
      ...(next < matching.length ? { cursor: String(next) } : {}),
    };
  };

  const asHtml = (text: string) => (text === "" ? "" : `<p>${text.replaceAll("&", "&amp;").replaceAll("<", "&lt;")}</p>`);

  /** What stands beside a text of the signed-in account's own. */
  const aroundOwn = (url: string, can_delete: boolean): GithubAround => ({ reactions: [], edited: false, can_react: true, can_edit: true, can_delete, url });

  const itemNamed = (kind: GithubKind, number: number) => {
    const item = (kind === "issue" ? github.issues : github.pulls)?.[number];
    if (item === undefined) throw new RpcFailure("not_found", `#${number} is not on GitHub.`);
    return item;
  };

  const outside = createFakeOutside({
    all: () => [...Object.values(github.issues ?? {}), ...Object.values(github.pulls ?? {})],
    named: itemNamed,
    changed(item) {
      const { outside: _, ...summary } = item.summary;
      const row = outsideRow(item);
      replaceSummary(row === undefined ? summary : { ...summary, outside: row });
      // The core works the marks out anew on its kept copy too.
      const { number } = summary;
      if ("sub_issues" in item) github.kept = { ...github.kept, issues: { ...github.kept?.issues, [number]: item } };
      else github.kept = { ...github.kept, pulls: { ...github.kept?.pulls, [number]: item } };
    },
  });

  const issueLink = (number: number): GithubLink => {
    const { title, url, state } = summaryOf("issue", number);
    return { kind: "issue", number, title, url, state };
  };

  /** What GitHub's timeline says of a change; a text's own leaves no trace there. */
  const eventOf = (change: GithubChange, milestone?: string): Partial<GithubEvent> & { kind: GithubEventKind } | undefined => {
    switch (change.type) {
      case "title":
        return { kind: "renamed", subject: change.title };
      case "label":
        return { kind: change.on ? "labeled" : "unlabeled", subject: change.name, color: github.meta?.labels.find((l) => l.name === change.name)?.color };
      case "assignee":
        return { kind: change.on ? "assigned" : "unassigned", subject: change.login };
      case "milestone":
        return { kind: change.number === undefined ? "demilestoned" : "milestoned", subject: milestone };
      case "locked":
        return { kind: change.on ? "locked" : "unlocked" };
      case "pinned":
        return { kind: change.on ? "pinned" : "unpinned" };
      case "sub_issue":
        return { kind: change.on ? "sub_issue_added" : "sub_issue_removed", subject: `#${change.number} ${issueLink(change.number).title}` };
      default:
        return undefined;
    }
  };

  const changeItem = (kind: GithubKind, number: number, change: GithubChange) => {
    const before = itemNamed(kind, number);
    refuseChange(before, change);
    const after = applied(before, change, { meta: github.meta, issue: issueLink });
    const event = eventOf(change, (after.details.milestone ?? before.details.milestone)?.title);
    const rendered = <T extends { body_html: string; markdown?: string }>(text: T): T => ({ ...text, body_html: text.body_html || asHtml(text.markdown ?? "") });
    const item = {
      ...rendered(after),
      summary: { ...after.summary, updated_ms: Date.now() },
      timeline: [
        ...after.timeline.map((entry) =>
          entry.type === "event" ? entry : entry.type === "comment" ? rendered(entry) : { ...rendered(entry), comments: entry.comments.map(rendered) },
        ),
        ...(event === undefined ? [] : [{ type: "event" as const, actor: viewer(), at_ms: Date.now(), ...event }]),
      ],
    };
    if ("sub_issues" in item) {
      github.issues = { ...github.issues, [number]: item };
      const sub = change.type === "sub_issue" ? github.issues[change.number] : undefined;
      if (change.type === "sub_issue" && sub !== undefined) sub.parent = change.on ? issueLink(number) : undefined;
    } else github.pulls = { ...github.pulls, [number]: item };
    replaceSummary(item.summary);
  };

  /**
   * Puts a new issue or pull request at the top of its list, numbered after every other, and keeps
   * it so it can be opened; a pull request is on `head` into `base`.
   */
  const open = (
    projectId: string,
    kind: GithubKind,
    title: string,
    labels: string[],
    more: { body?: string; assignees?: string[]; base?: string; head?: string; draft?: boolean } = {},
  ): GithubLink => {
    const number = Math.max(0, ...[...pages.issue, ...pages.pull].map((s) => s.number)) + 1;
    const url = `${repoUrl(projectId)}/${kind === "issue" ? "issues" : "pull"}/${number}`;
    const now = Date.now();
    const summary: GithubSummary = {
      kind,
      number,
      title,
      state: "open",
      draft: kind === "pull" && more.draft === true,
      author: viewer(),
      created_ms: now,
      updated_ms: now,
      comments: 0,
      labels: labels.map((name) => ({ name, color: "8b949e" })),
      url,
    };
    pages[kind].unshift(summary);
    const item = {
      summary,
      body_html: asHtml(more.body ?? ""),
      markdown: more.body ?? "",
      around: aroundOwn(url, false),
      details: { locked: false, subscribed: true, can_manage: true },
      assignees: more.assignees ?? [],
      timeline: [],
      more_on_github: false,
    };
    if (kind === "issue") github.issues = { ...github.issues, [number]: { ...item, pinned: false, sub_issues: [], linked: [] } };
    else
      github.pulls = {
        ...github.pulls,
        [number]: {
          ...item,
          base: more.base ?? "main",
          head: more.head ?? "",
          additions: 0,
          deletions: 0,
          changed_files: 0,
          commits: [],
          checks: [],
        },
      };
    return { kind, number, title, url };
  };

  const isKept = (url: string) => !/^(about|data|blob):/i.test(url);
  const pageMatches = (query: string) => {
    const wanted = query.trim().toLowerCase();
    return (page: { url: string; title: string }) =>
      page.title.toLowerCase().includes(wanted) || page.url.toLowerCase().includes(wanted);
  };

  const draftNamed = (id: string) => {
    const found = drafts.find((d) => d.id === id);
    if (found === undefined) throw new RpcFailure("not_found", "That draft does not exist.");
    return found;
  };

  const saveDraft = (draft: IssueDraft) => {
    drafts = drafts.map((d) => (d.id === draft.id ? draft : d));
    return changed("draft.changed", draft);
  };

  const skillNamed = (id: string) => {
    const found = skills.find((s) => s.id === id);
    if (found === undefined) throw new RpcFailure("not_found", "This skill's card is no longer kept here.");
    return found;
  };

  const checkPin = (pin: string | undefined) => {
    const now = Date.now();
    if ((skillLock.locked_until_ms ?? 0) > now) throw new RpcFailure("conflict", "Too many wrong PINs. Try again in 5 minutes.");
    delete skillLock.locked_until_ms;
    if (pin === skillPin) return void (pinTries = PIN_TRIES);
    pinTries--;
    if (pinTries > 0) throw new RpcFailure("conflict", `That is not your PIN. You have ${pinTries} more ${pinTries === 1 ? "try" : "tries"}.`);
    pinTries = PIN_TRIES;
    skillLock.locked_until_ms = now + 5 * 60_000;
    throw new RpcFailure("conflict", "Too many wrong PINs. Try again in 5 minutes.");
  };

  const saveSkill = (id: string, change: Partial<SkillProposal>) => {
    const skill = skillNamed(id);
    if (skill.state !== "open") throw new RpcFailure("conflict", "That skill was decided already.");
    const saved = { ...skill, ...change, revision: skill.revision + 1 };
    skills = skills.map((s) => (s.id === id ? saved : s));
    return changed("skill.changed", saved);
  };

  const proposalNamed = (id: string) => {
    const found = proposals.find((p) => p.id === id);
    if (found === undefined) throw new RpcFailure("not_found", "This project's card is no longer kept here.");
    return found;
  };

  const closeProposal = (id: string, change: Partial<ProjectProposal>) => {
    const proposal = proposalNamed(id);
    if (proposal.state !== "open") throw new RpcFailure("conflict", "That card was decided already.");
    const saved = { ...proposal, ...change, files: [], revision: proposal.revision + 1 };
    proposals = proposals.map((p) => (p.id === id ? saved : p));
    return changed("project.proposal_changed", saved);
  };

  const afterMergeNamed = (id: string) => {
    const found = afterMerges.find((a) => a.id === id);
    if (found === undefined) throw new RpcFailure("not_found", "This command's card is no longer kept here.");
    return found;
  };

  const closeAfterMerge = (id: string, state: AfterMerge["state"]) => {
    const { before: _, app_paths_before: __, ...open } = afterMergeNamed(id);
    if (open.state !== "open") throw new RpcFailure("conflict", "This card is closed.");
    const saved: AfterMerge = { ...open, state, revision: open.revision + 1 };
    afterMerges = afterMerges.map((a) => (a.id === id ? saved : a));
    return changed("after_merge.changed", saved);
  };

  /** Whether the draft's session is on another device, which then has the draft. */
  const elsewhere = (draft: IssueDraft) => {
    const sessionId = threads.find((t) => t.id === draft.thread_id)?.session_id;
    const place = sessions.find((s) => s.id === sessionId)?.place?.type;
    return place === "moved" || place === "arriving";
  };

  const openDraft = (id: string) => {
    const draft = draftNamed(id);
    if (elsewhere(draft)) throw new RpcFailure("conflict", "That draft is on your other device, with its session.");
    if (draft.state !== "draft") throw new RpcFailure("conflict", `That draft was already ${draft.state}.`);
    return draft;
  };

  const eachOnce = (ids: string[]) => {
    if (new Set(ids).size !== ids.length) throw new RpcFailure("bad_request", "An id is given twice.");
  };

  const saveDevices = (next: Devices) => {
    devices = next;
    return changed("devices.changed", next);
  };

  const saveFiles = (id: string, files: FilesSent) =>
    saveDevices({ ...devices, devices: devices.devices.map((d) => (d.id === id ? { ...d, files } : d)) });
  const filesTo = (id: string) => devices.devices.find((d) => d.id === id)?.files;

  const savePairing = (pairing: Pairing | undefined, paired = devices.devices) => {
    const { pairing: _, ...rest } = devices;
    return saveDevices({ ...rest, devices: paired, ...(pairing === undefined ? {} : { pairing }) });
  };

  const openPairing = () => {
    if (devices.pairing === undefined || devices.pairing.failed !== undefined)
      throw new RpcFailure("conflict", "Press Pair a device on both devices first.");
    return devices.pairing;
  };

  const askDigits = (device: FoundDevice) => {
    const { until_ms, found } = openPairing();
    savePairing({ until_ms, found, confirm: { device, digits: "048213", confirmed_here: false } });
    return {};
  };

  const deviceNamed = (id: string) => {
    const found = devices.devices.find((d) => d.id === id);
    if (found === undefined) throw new RpcFailure("not_found", "That device is not paired.");
    return found;
  };

  const movingNow = (move: Move) => !["done", "failed", "cancelled"].includes(move.phase.type);

  const saveMove = (next: Omit<Move, "updated_ms">) => {
    const move: Move = { ...next, updated_ms: Date.now() };
    moves = [...moves.filter((m) => m.session_id !== move.session_id), move];
    return changed("move.changed", move);
  };

  // As the core sends it, a session that is here says nothing of its place.
  const setPlace = (sessionId: string, place: SessionPlace) => {
    const { place: _, ...rest } = sessionNamed(sessionId);
    const updated: Session = place.type === "here" ? rest : { ...rest, place };
    sessions = sessions.map((s) => (s.id === sessionId ? updated : s));
    return changed("session.changed", withUnread(updated));
  };

  const stepMove = (id: string, [phase, ...rest]: MovePhase[]) => {
    if (phase === undefined) return;
    setTimeout(() => {
      const move = moves.find((m) => m.id === id);
      // Its session may have been deleted meanwhile.
      if (move === undefined || !movingNow(move)) return;
      const { session_id, device_id, device } = move;
      if (phase.type === "closing") setPlace(session_id, { type: "moving", device });
      if (phase.type === "handing_over") setPlace(session_id, { type: "moved", device_id, device });
      saveMove({ ...move, phase });
      stepMove(id, rest);
    }, STEP_MS);
  };

  const checkMove = (sessionId: string, deviceId: string): MoveCheck => {
    sessionNamed(sessionId);
    const device = deviceNamed(deviceId);
    if (!device.online) return { problem: `${device.name} is off.`, running: [], shares_folder: [] };
    return seed.moveChecks?.[sessionId] ?? { running: [], shares_folder: [] };
  };
  const phoneChanged = (next: PhoneStatus) => changed("phone.changed", (phone = next));
  const phoneNamed = (id: string) => {
    const known = phone.phones.find((p) => p.id === id);
    if (known === undefined) throw new RpcFailure("not_found", "That iPhone is not paired.");
    return known;
  };
  const savePhoneFiles = (id: string, state: FilesSentState, count: number) =>
    phoneChanged({ ...phone, phones: phone.phones.map((p) => (p.id === id ? { ...p, files: { count, to: "the Feresa folder", state } } : p)) });

  const answers: Answers = {
    hello: () => ({ protocol_version: PROTOCOL_VERSION, core_version: "fake", dev: true }),
    "project.list": () => projects,
    "project.add": ({ path }) => {
      if (!/^[a-z]:[\\/]/i.test(path))
        throw new RpcFailure("bad_request", `Give the full path of the folder, not ${path}.`);
      const key = (p: string) => p.replaceAll("/", "\\").replace(/\\+$/, "").toLowerCase();
      if (projects.some((p) => key(p.path) === key(path)))
        throw new RpcFailure("conflict", `${path} is already a project.`);
      const clean = path.replace(/[\\/]+$/, "");
      const created: Project = {
        id: `fake-project-${nextId++}`,
        name: clean.split(/[\\/]/).pop() ?? clean,
        path: clean,
        is_git: false,
        position: firstPosition(projects),
        collapsed: false,
        created_ms: Date.now(),
      };
      projects.push(created);
      return changed("project.changed", created);
    },
    "project.chats": () => {
      const there = projects.find((p) => p.chats);
      if (there !== undefined) return there;
      const created: Project = {
        id: `fake-project-${nextId++}`,
        name: "Chats",
        path: "C:\\Users\\kai\\AppData\\Local\\Feresa\\chats",
        is_git: false,
        chats: true,
        position: firstPosition(projects),
        collapsed: false,
        created_ms: Date.now(),
      };
      projects.push(created);
      return changed("project.changed", created);
    },
    "project.propose": ({ thread_id, name, prompt }) => {
      for (const { id } of proposals.filter((p) => p.thread_id === thread_id && p.state === "open"))
        closeProposal(id, { state: "replaced" });
      const proposal: ProjectProposal = {
        id: `fake-proposal-${nextId++}`,
        revision: 1,
        thread_id,
        name,
        prompt,
        state: "open",
        parent: "D:\\Repos\\Apps",
        files: ["plan.md", "sketches/"],
      };
      proposals.push(proposal);
      const body = { type: "project_card" as const, proposal_id: proposal.id, name, status: "done" as const };
      happens(thread_id, { type: "upsert", item: { id: `fake-item-${nextId++}`, at_ms: Date.now(), body } });
      return proposal;
    },
    "project.proposal": ({ proposal_id }) => proposalNamed(proposal_id),
    "project.dismiss": ({ proposal_id }) => closeProposal(proposal_id, { state: "dismissed" }),
    "project.create": ({ proposal_id, name, parent, git }) => {
      const { thread_id } = proposalNamed(proposal_id);
      const path = `${parent.replace(/[\\/]+$/, "")}\\${name}`;
      if (projects.some((p) => p.path.toLowerCase() === path.toLowerCase()))
        throw new RpcFailure("conflict", `There is already a folder ${path}. Pick another name.`);
      const created: Project = {
        id: `fake-project-${nextId++}`,
        name,
        path,
        is_git: git,
        position: firstPosition(projects),
        collapsed: false,
        created_ms: Date.now(),
      };
      projects.push(created);
      emit("project.changed", created);
      const session = { ...sessionNamed(threads.find((t) => t.id === thread_id)!.session_id), became: name, safe_to_remove: true };
      sessions = sessions.map((s) => (s.id === session.id ? session : s));
      emit("session.changed", withUnread(session));
      return closeProposal(proposal_id, { state: "created", name, project_id: created.id, path });
    },
    "project.remove_check": ({ project_id }) => {
      const its = new Set(sessions.filter((s) => s.project_id === project_id).map((s) => s.id));
      return {
        id: `check-${project_id}`,
        made: seed.projectTemps?.[project_id],
        merging: landings.filter((it) => its.has(it.session_id) && it.after === undefined).map((it) => it.pull!),
      };
    },
    "project.remove": ({ project_id }) => {
      if (!projects.some((p) => p.id === project_id))
        throw new RpcFailure("not_found", "That project is not in Feresa.");
      const gone = new Set(sessions.filter((s) => s.project_id === project_id).map((s) => s.id));
      projects = projects.filter((p) => p.id !== project_id);
      sessions = sessions.filter((s) => !gone.has(s.id));
      threads = threads.filter((t) => !gone.has(t.session_id));
      moves = moves.filter((m) => !gone.has(m.session_id));
      emit("project.removed", { project_id });
      return {};
    },
    "project.update": ({ project_id, collapsed }) => {
      const found = projects.find((p) => p.id === project_id);
      if (found === undefined) throw new RpcFailure("not_found", "That project is not in Feresa.");
      if (collapsed === undefined) return found;
      const updated = { ...found, collapsed };
      projects = projects.map((p) => (p.id === project_id ? updated : p));
      return changed("project.changed", updated);
    },
    "project.reorder": ({ project_ids }) => {
      eachOnce(project_ids);
      const next = reorder(projects, project_ids);
      for (const [i, project] of next.entries()) if (project !== projects[i]) emit("project.changed", project);
      projects = next;
      return {};
    },
    "project.commands": ({ project_id }) => {
      if (!projects.some((p) => p.id === project_id))
        throw new RpcFailure("not_found", "That project is not in Feresa.");
      return seed.commands?.[project_id] ?? [];
    },
    "project.start_settings": ({ project_id }) => startSettingsOf(project_id),
    "project.set_start_settings": ({ project_id, skill, files, after_merge, after_merge_about, app_install }) => {
      const after = after_merge ?? startSettings.get(project_id)?.after_merge;
      const about = after && (after_merge_about ?? startSettings.get(project_id)?.after_merge_about);
      const install = app_install ?? startSettings.get(project_id)?.app_install;
      startSettings.set(project_id, { ...(skill === undefined ? {} : { skill }), files, ...(after ? { after_merge: after } : {}), ...(about ? { after_merge_about: about } : {}), ...(install ? { app_install: install } : {}) });
      return startSettingsOf(project_id);
    },
    "project.untracked": ({ project_id, folder }) => seed.untracked?.[project_id]?.[folder] ?? [],
    "session.list": ({ project_id }) =>
      sessions.filter((s) => project_id === undefined || s.project_id === project_id).map(withUnread),
    "session.create": ({ project_id, title, worktree, from, more_issues = [] }) => {
      const project = projects.find((p) => p.id === project_id);
      if (project === undefined) throw new RpcFailure("not_found", "That project is not in Feresa.");
      if (worktree && !project.is_git)
        throw new RpcFailure("bad_request", "This project folder is not a git repository.");
      const now = Date.now();
      const id = `fake-session-${nextId++}`;
      const numbers = [from, ...more_issues].flatMap((link) => (link?.kind === "issue" ? [link.number] : []));
      const branch =
        numbers.length > 1
          ? `issues-${numbers.sort((a, b) => a - b).join("-")}`
          : from?.kind === "issue"
            ? `issue-${from.number}`
            : `feresa/${id}`;
      const created: Session = {
        id,
        project_id,
        title: title ?? "New session",
        workdir: worktree ? `${project.path}-worktrees\\${id}` : project.chats ? `${project.path}\\${id}` : project.path,
        ...(worktree ? { worktree: { branch, base: "main", made_by_feresa: true }, branch } : {}),
        ...(from?.kind === "issue" ? { issue: from } : from?.kind === "pull" ? { pull: from } : {}),
        ...(more_issues.length > 0 ? { more_issues } : {}),
        pinned: false,
        archived: false,
        status: "idle",
        unread: false,
        position: firstPosition(sessions),
        created_ms: now,
        updated_ms: now,
      };
      sessions.push(created);
      return changed("session.changed", created);
    },
    "session.create_from_own": ({ project_id }) => answers["session.create"]!({ project_id, worktree: true }),
    "project.own_work": ({ project_id }) => seed.ownWork?.[project_id] ?? { has_remote: true, commits: 0, files: 0 },
    "device.check_project": ({ project_id }) => seed.projectChecks?.[project_id] ?? {},
    "session.update": ({ session_id, title, pinned, archived }) => {
      const updated = { ...sessionNamed(session_id) };
      if (title !== undefined) updated.title = title;
      if (pinned !== undefined) updated.pinned = pinned;
      if (pinned === true && !sessionNamed(session_id).pinned)
        updated.pinned_position = firstPosition(
          sessions.filter((s) => s.pinned).map((s) => ({ id: s.id, position: s.pinned_position ?? s.position })),
        );
      if (pinned === false) delete updated.pinned_position;
      if (archived !== undefined) updated.archived = archived;
      sessions = sessions.map((s) => (s.id === session_id ? updated : s));
      const chat = title === undefined ? undefined : firstChat(session_id);
      if (chat !== undefined) setChatTitle(chat, updated.title);
      return changed("session.changed", withUnread(updated));
    },
    "session.reorder": ({ session_ids }) => {
      eachOnce(session_ids);
      const flags = new Set(sessions.filter((s) => session_ids.includes(s.id)).map((s) => s.pinned));
      if (flags.size > 1)
        throw new RpcFailure("bad_request", "Pinned sessions are ordered apart from their projects' lists.");
      const next = reorder(sessions, session_ids);
      for (const [i, session] of next.entries()) if (session !== sessions[i]) emit("session.changed", withUnread(session));
      sessions = next;
      return {};
    },
    "session.delete_check": ({ session_id }) => {
      const session = sessionNamed(session_id);
      const worktree = session.worktree;
      const made = seed.made?.[session_id];
      const id = `check-${session_id}`;
      const waits = landings.filter((it) => it.session_id === session_id && it.after === undefined).map((it) => it.pull!);
      const merging = waits.length > 0 ? waits : undefined;
      if (!worktree?.made_by_feresa) return made === undefined && merging === undefined ? {} : { id, made, merging };
      return {
        id,
        made,
        merging,
        worktree: seed.deleteChecks?.[session_id] ?? {
          path: session.workdir,
          branch: worktree.branch,
          uncommitted: 0,
          unbranched: 0,
          unpushed: 0,
          merged: true,
          branch_kept: false,
        },
      };
    },
    "folder.ask": ({ folders }) => ({ shown: folders, stay: [] }),
    "folder.check": ({ folders }) => ({
      id: "check-folders",
      folders: folders.map(
        (path) =>
          seed.folders?.find((one) => one.path === path && !deletedFolders.has(path)) ?? {
            path,
            whose: "",
            gone: true,
            uncommitted: 0,
            unbranched: 0,
          },
      ),
    }),
    "folder.sizes": ({ folders }) => (seed.folderSizes ?? []).filter((one) => folders.includes(one.path)),
    "folder.delete": ({ folder }) => {
      deletedFolders.add(folder);
      return {};
    },
    "session.made_sizes": ({ session_id }) => seed.madeSizes?.[session_id] ?? [],
    "session.delete": ({ session_id }) => {
      sessionNamed(session_id);
      sessions = sessions.filter((s) => s.id !== session_id);
      threads = threads.filter((t) => t.session_id !== session_id);
      terminals = terminals.filter((t) => t.session_id !== session_id);
      moves = moves.filter((m) => m.session_id !== session_id);
      emit("session.removed", { session_id });
      return {};
    },
    "thread.list": ({ session_id }) => threads.filter((t) => t.session_id === session_id),
    "thread.get": ({ thread_id }) => {
      const found = threads.find((t) => t.id === thread_id);
      if (found === undefined) throw new RpcFailure("not_found", "That chat does not exist.");
      return found;
    },
    "thread.create": ({ session_id, agent }) => {
      const { title } = sessionNamed(session_id);
      const named = title !== "New session" && firstChat(session_id) === undefined;
      const now = Date.now();
      const created: Thread = {
        id: `fake-thread-${nextId++}`,
        session_id,
        agent,
        title: named ? title : agent === "claude" ? "Claude Code" : "Codex",
        status: "idle",
        unread: false,
        created_ms: now,
        updated_ms: now,
      };
      threads.push(created);
      snapshots[created.id] = {
        thread: created,
        seq: 0,
        total_items: 0,
        first_index: 0,
        items: [],
        meta: { models: [], efforts: [], modes: [], slash_commands: [], rate_limits: [], mcp_servers: [] },
      };
      return changed("thread.changed", created);
    },
    "thread.rename": ({ thread_id, title }) => {
      const found = threads.find((t) => t.id === thread_id);
      if (found === undefined) throw new RpcFailure("not_found", "That chat does not exist.");
      if (firstChat(found.session_id)?.id === thread_id) {
        const session = { ...sessionNamed(found.session_id), title };
        sessions = sessions.map((s) => (s.id === session.id ? session : s));
        emit("session.changed", withUnread(session));
      }
      return setChatTitle(found, title);
    },
    "load.watch": ({ on }) => (on ? (seed.load ?? null) : null),
    "programs.list": ({ thread_id }) => programs[thread_id] ?? { programs: [], unsure: [] },
    "programs.watch": ({ thread_id }) => {
      if (thread_id !== undefined) emit("programs.changed", { thread_id, programs: [], unsure: [], ...programs[thread_id] });
      return {};
    },
    "programs.stop": ({ thread_id, program: id }) => {
      const all = programs[thread_id];
      const program = all?.programs.find((p) => p.id === id);
      if (all === undefined || program === undefined)
        throw new RpcFailure("not_found", `${id} is no program of this session that Feresa follows, so nothing was stopped.`);
      const left = seed.programsLeft?.[id] ?? [];
      if (left.length === 0) {
        const ended = { at_ms: Date.now(), code: 1 };
        const programsNow = all.programs.map((p) => (p.id === id ? { ...p, cpu: undefined, ram: 0, inside: [], ended } : p));
        programs[thread_id] = { ...all, programs: programsNow };
        emit("programs.changed", { thread_id, ...programs[thread_id] });
      }
      return { name: program.name, ended: program.inside.length - left.length, left };
    },
    "core.shutdown": () => ({}),
    "core.handover": () => ({}),
    "core.taken_back": () => ({ all: true }),
    "core.at_work": () => ({
      agents: sessions.filter((s) => s.place === undefined && (s.status === "running" || s.status === "needs_you")).length,
      moves: 0,
      commands: deviceTasks.helping.length,
      files: 0,
      screens: 0,
      arriving: false,
    }),
    "thread.mark_read": ({ thread_id }) => {
      const found = threads.find((t) => t.id === thread_id);
      if (found === undefined) throw new RpcFailure("not_found", "That chat does not exist.");
      if (!found.unread) return {};
      const read = { ...found, unread: false };
      threads = threads.map((t) => (t.id === thread_id ? read : t));
      changed("thread.changed", read);
      const session = sessions.find((s) => s.id === found.session_id);
      if (session !== undefined) {
        const seen = withUnread(session);
        // As in the core, a session that joins another group goes first.
        if (groupOf(markHere(seen), true) !== groupOf(markHere(seen), seen.unread)) {
          seen.position = firstPosition(sessions);
          sessions = sessions.map((s) => (s.id === seen.id ? { ...s, position: seen.position } : s));
        }
        changed("session.changed", seen);
      }
      return {};
    },
    "thread.read": ({ thread_id, read }) => {
      markRead(thread_id, read);
      return {};
    },
    "thread.open": ({ thread_id, tail }) => {
      const snapshot = snapshots[thread_id];
      if (snapshot === undefined) throw new RpcFailure("not_found", `no thread ${thread_id}`);
      subscribed.add(thread_id);
      if (tail === undefined || tail >= snapshot.items.length) return snapshot;
      const first = snapshot.items.length - tail;
      const items = snapshot.items.slice(first);
      const isList = (item: Item) => item.body.type === "todo";
      const steps = items.some(isList) ? undefined : snapshot.items.findLast(isList);
      return {
        ...snapshot,
        first_index: snapshot.first_index + first,
        items,
        ...(steps === undefined ? {} : { steps }),
      };
    },
    "thread.items": ({ thread_id, start, limit }) => {
      const snapshot = snapshots[thread_id];
      if (snapshot === undefined) throw new RpcFailure("not_found", `no thread ${thread_id}`);
      const from = start - snapshot.first_index;
      return snapshot.items.slice(Math.max(0, from), Math.max(0, from + limit));
    },
    "thread.cards": ({ thread_id }) =>
      (snapshots[thread_id]?.items ?? []).filter(({ body }) => {
        if (body.type === "issue_draft") return drafts.some((d) => d.id === body.draft_id && d.state === "draft" && !elsewhere(d));
        if (body.type === "approval") return body.state === "pending";
        if (body.type === "project_card") return proposals.some((p) => p.id === body.proposal_id && p.state === "open");
        if (body.type === "after_merge_card") return afterMerges.some((a) => a.id === body.suggestion_id && a.state === "open");
        return body.type === "skill_card" && skills.some((s) => s.id === body.skill_id && s.state === "open");
      }),
    "thread.send": ({ thread_id }) => {
      const sessionId = threads.find((t) => t.id === thread_id)?.session_id;
      const waiting = moves.find((m) => m.session_id === sessionId && m.phase.type === "waiting");
      if (waiting !== undefined) saveMove({ ...waiting, phase: { type: "cancelled" } });
      markRead(thread_id, { to_ms: Date.now() });
      return { item_id: `fake-item-${nextId++}` };
    },
    "thread.stop": () => ({}),
    "thread.send_now": () => ({}),
    "thread.queue_hold": () => ({}),
    "thread.queue_remove": () => ({}),
    "thread.queue_move": () => ({}),
    "thread.queue_edit": () => ({}),
    "thread.stop_task": ({ thread_id, task_id }) => {
      const snapshot = snapshots[thread_id];
      const tasks = snapshot?.meta.background_tasks;
      if (snapshot === undefined || !tasks?.some((task) => task.id === task_id)) return {};
      const ended = { outcome: "stopped" as const, at_ms: Date.now() };
      const background_tasks = tasks.map((task) => (task.id === task_id ? { ...task, ended } : task));
      const next = { ...snapshot, seq: snapshot.seq + 1, meta: { ...snapshot.meta, background_tasks } };
      snapshots[thread_id] = next;
      emit("thread.event", { thread_id, seq: next.seq, event: { type: "meta", meta: next.meta } });
      return {};
    },
    "thread.prewarm": () => ({}),
    "thread.retry": () => ({}),
    "thread.rewind_check": ({ thread_id, item_id }) => ({
      messages: fromItem(thread_id, item_id).filter((item) => item.body.type === "user_message").length,
      files: seed.rewinds?.[item_id] ?? { type: "ready", changes: [] },
    }),
    "thread.rewind": ({ thread_id, item_id, files }) => {
      const gone = fromItem(thread_id, item_id);
      const found = seed.rewinds?.[item_id];
      const messages = gone.filter((item) => item.body.type === "user_message").length;
      const put = files && found?.type === "ready" ? found.changes.length : 0;
      rewound.set(thread_id, gone);
      for (const item of [...gone].reverse()) happens(thread_id, { type: "removed", item_id: item.id });
      happens(thread_id, { type: "meta", meta: { ...snapshots[thread_id]!.meta, rewound: { messages, files: put } } });
      return {};
    },
    "thread.rewind_undo": ({ thread_id }) => {
      const gone = rewound.get(thread_id);
      if (gone === undefined) throw new RpcFailure("conflict", "There is nothing to undo any more.");
      rewound.delete(thread_id);
      for (const item of gone) happens(thread_id, { type: "upsert", item });
      const { rewound: _, ...meta } = snapshots[thread_id]!.meta;
      happens(thread_id, { type: "meta", meta });
      return {};
    },
    "thread.fork_check": () => seed.fork ?? { worktree: true, files: true },
    "thread.fork": ({ thread_id, item_id, new_session }) => {
      const from = threads.find((t) => t.id === thread_id);
      const snapshot = snapshots[thread_id];
      if (from === undefined || snapshot === undefined) throw new RpcFailure("not_found", "That chat does not exist.");
      const now = Date.now();
      const beside = sessionNamed(from.session_id);
      const title = `Fork: ${from.title}`;
      const id = `fake-session-${nextId++}`;
      const session = new_session ? { ...beside, id, title, pinned: false, status: "idle" as const, position: firstPosition(sessions) } : beside;
      if (new_session) {
        sessions.push(session);
        emit("session.changed", session);
      }
      const created: Thread = { ...from, id: `fake-thread-${nextId++}`, session_id: session.id, title, status: "idle", created_ms: now, updated_ms: now };
      threads.push(created);
      const items = snapshot.items.slice(0, snapshot.items.findIndex((item) => item.id === item_id) + 1);
      snapshots[created.id] = { ...snapshot, thread: created, seq: 0, items, total_items: snapshot.first_index + items.length };
      return changed("thread.changed", created);
    },
    "thread.set_model": () => ({}),
    "thread.set_mode": () => ({}),
    "thread.context": () => ({ used: 0, categories: [], breakdown: [] }),
    "changes.list": ({ session_id }) => changes[session_id] ?? { is_git: true, base: "main", files: [] },
    "changes.diff": ({ path }) => {
      const diff = seed.diffs?.[path];
      if (diff === undefined) throw new RpcFailure("not_found", `${path} has no changes.`);
      return diff;
    },
    "changes.discard": ({ session_id, path }) => {
      const now = changes[session_id];
      if (now !== undefined) changes[session_id] = { ...now, files: now.files.filter((f) => f.path !== path) };
      return {};
    },
    "thread.answer_approval": () => ({}),
    "thread.check_held": ({ thread_id, item_id }) => {
      const now = (check: HeldCheck) => {
        const item = snapshots[thread_id]?.items.find((one) => one.id === item_id);
        if (item?.body.type !== "approval" || item.body.held === undefined) throw new RpcFailure("not_found", "That command does not wait any more.");
        happens(thread_id, { type: "upsert", item: { ...item, body: { ...item.body, held: { ...item.body.held, check } } } });
      };
      now({ type: "reading" });
      setTimeout(() => now({ type: "said", verdict: "looks_fine", why: "It only counts the lines of the notes and prints the sum. It changes and sends nothing." }), HELD_CHECK_MS);
      return {};
    },
    "thread.answer_question": () => ({}),
    "thread.answer_plan": () => ({}),
    "files.search": ({ query, limit }) =>
      (seed.files ?? []).filter((f) => f.toLowerCase().includes(query.toLowerCase())).slice(0, limit),
    "files.folder": ({ folder }) => {
      const within = folder === "" ? "" : `${folder}/`;
      const entries = new Map<string, FolderEntry>();
      for (const path of files.keys()) {
        if (!path.startsWith(within)) continue;
        const [name, ...rest] = path.slice(within.length).split("/") as [string, ...string[]];
        const own = within + name;
        const ignored = (seed.ignored ?? []).some((one) => one === own || (one.startsWith(`${own}/`) && !(seed.files ?? []).some((f) => f.startsWith(`${own}/`))));
        entries.set(name, { name, folder: rest.length > 0, ignored });
      }
      const sorted = [...entries.values()].sort((a, b) => Number(b.folder) - Number(a.folder) || a.name.localeCompare(b.name));
      return { entries: sorted, more: 0 };
    },
    "files.named": ({ session_id, paths }) => paths.map((path) => fileNamed(session_id, path) ?? null),
    "files.read": ({ path, known }) => {
      const text = files.get(path);
      if (text === undefined) throw new RpcFailure("not_found", "There is no such file in this session's folder.");
      const version = versionOf(text);
      if (known === version) return { version, content: { type: "same" } };
      const [, media_type, data_base64] = /^data:([^;]+);base64,(.*)$/s.exec(text) ?? [];
      if (media_type !== undefined) return { version, content: { type: "image", media_type, data_base64: data_base64! } };
      return { version, content: text.includes("\0") ? { type: "other" } : { type: "text", text } };
    },
    "files.write": ({ path, text, version }) => {
      const now = files.get(path);
      if ((now === undefined ? undefined : versionOf(now)) !== version)
        throw new RpcFailure("conflict", "The file changed since it was read.");
      files.set(path, text);
      return { version: versionOf(text) };
    },
    "files.exist": ({ paths }) =>
      paths.map((path) => {
        const wanted = path.replace(/\\/g, "/").toLowerCase();
        return (seed.files ?? []).some((f) => f.toLowerCase() === wanted || f.toLowerCase().startsWith(`${wanted}/`));
      }),
    "image.get": ({ image_id }) => {
      const image = seed.images?.[image_id];
      if (image === undefined) throw new RpcFailure("not_found", `no image ${image_id}`);
      return image;
    },
    "terminal.list": ({ session_id }) => terminals.filter((t) => t.session_id === session_id),
    "terminal.create": ({ session_id, host, run }) => {
      sessionNamed(session_id);
      const name = host ?? run?.split("/").pop() ?? "Terminal";
      const taken = new Set(terminals.filter((t) => t.session_id === session_id).map((t) => t.title));
      let n = 1;
      while (taken.has(n === 1 ? name : `${name} ${n}`)) n++;
      const created: Terminal = {
        id: `fake-terminal-${nextId++}`,
        session_id,
        title: n === 1 ? name : `${name} ${n}`,
        shell: host === undefined ? "pwsh.exe" : "ssh.exe",
        ...(host === undefined ? {} : { host }),
        status: "running",
        created_ms: Date.now(),
      };
      terminals.push(created);
      if (host !== undefined) emit("terminal.output", { terminal_id: created.id, data: hostPrompt("/home/me", host) });
      if (run !== undefined) emit("terminal.output", { terminal_id: created.id, data: `${run} ran.\r\n` });
      return changed("terminal.changed", created);
    },
    "terminal.attach": ({ terminal_id }) => ({
      terminal: terminalNamed(terminal_id),
      scrollback: scrollback[terminal_id] ?? "",
    }),
    "terminal.detach": () => ({}),
    "terminal.input": ({ terminal_id, data }) => {
      const { host } = terminalNamed(terminal_id);
      const to = /cd (\S+)\r$/.exec(data)?.[1];
      if (host !== undefined && to !== undefined)
        emit("terminal.output", { terminal_id, data: `cd ${to}\r\n${hostPrompt(to, host)}` });
      return {};
    },
    "terminal.resize": ({ terminal_id }) => {
      terminalNamed(terminal_id);
      return {};
    },
    "terminal.close": ({ terminal_id }) => {
      terminalNamed(terminal_id);
      terminals = terminals.filter((t) => t.id !== terminal_id);
      emit("terminal.removed", { terminal_id });
      return {};
    },
    "ssh.hosts": () => seed.ssh?.hosts ?? [],
    "ssh.folder": ({ path = "/home/me" }) => {
      const inside = path === "/" ? "/" : `${path}/`;
      const entries = new Map<string, SshEntry>();
      for (const [file, text] of Object.entries(hostFiles)) {
        if (!file.startsWith(inside)) continue;
        const [name, ...deeper] = file.slice(inside.length).split("/");
        const folder = deeper.length > 0;
        entries.set(name!, { name: name!, folder, ...(folder ? {} : { size: text.length }) });
      }
      if (entries.size === 0) throw new RpcFailure("not_found", `${path} is not on the host any more.`);
      const sorted = [...entries.values()].sort((a, b) => Number(b.folder) - Number(a.folder) || a.name.localeCompare(b.name));
      return { path, entries: sorted, left_out: 0 };
    },
    "ssh.file": ({ path }) => {
      const text = hostFiles[path];
      if (text === undefined) throw new RpcFailure("not_found", `${path} is not on the host any more.`);
      if (path.endsWith(".gz")) return { kind: "other", size: 1_288_490_189 };
      return { kind: "text", text, size: text.length };
    },
    "ssh.save": ({ host, path }) => {
      const at = path.lastIndexOf("/");
      const size = hostFiles[path]?.length ?? 0;
      const saved = { id: `x${nextId++}`, host, name: path.slice(at + 1), way: "save" as const, folder: path.slice(0, at) || "/", total: size };
      emit("ssh.transfer", { ...saved, done: 0, state: "running" });
      emit("ssh.transfer", { ...saved, done: size, state: "done" });
      return {};
    },
    "ssh.send": ({ host, folder, paths, replace }) => {
      const names = paths.map((path) => path.slice(path.lastIndexOf("\\") + 1));
      const there = names.filter((name) => hostFiles[`${folder}/${name}`] !== undefined);
      if (there.length > 0 && !replace) return { there };
      for (const name of names) {
        hostFiles[`${folder}/${name}`] = "sent";
        emit("ssh.transfer", { id: `x${nextId++}`, host, name, way: "send", folder, done: 4, total: 4, state: "done" });
      }
      return { there: [] };
    },
    "ssh.transfers": () => [],
    "ssh.transfer_stop": () => ({}),
    "github.status": () => github.status ?? { state: "ready", login: viewer() },
    "github.counts": ({ project_id }) =>
      keptHere(project_id)
        ? ownCounts(project_id)
        : (github.counts ?? {
            issues: pages.issue.filter((s) => s.state === "open").length,
            pulls: pages.pull.filter((s) => s.state === "open").length,
          }),
    "github.meta": ({ project_id }) =>
      keptHere(project_id) ? own.meta() : (github.meta ?? { labels: [], assignees: [], milestones: [], default_branch: "main", viewer: viewer() }),
    "github.list": ({ project_id, kind, closed, query, cursor, cached, priority_first }) => {
      if (cached && !keptHere(project_id)) return keptOr(cursor === undefined && query === "" && !closed && !priority_first ? github.kept?.pages?.[kind] : undefined);
      return pageOf(keptHere(project_id) ? (kind === "issue" ? own.summaries(project_id) : []) : pages[kind], { closed, query, cursor, priority_first });
    },
    "github.issue": ({ project_id, number, cached }) => {
      if (keptHere(project_id)) return own.issue(project_id, number);
      if (cached) return keptOr(github.kept?.issues?.[number]);
      const issue = github.issues?.[number];
      if (issue === undefined) throw new RpcFailure("not_found", `Issue #${number} is not on GitHub.`);
      return issue;
    },
    "github.pull": ({ number, cached }) => {
      if (cached) return keptOr(github.kept?.pulls?.[number]);
      const pull = github.pulls?.[number];
      if (pull === undefined) throw new RpcFailure("not_found", `Pull request #${number} is not on GitHub.`);
      return pull;
    },
    "github.pull_checks": ({ number }) => {
      const pull = github.pulls?.[number];
      if (pull === undefined) throw new RpcFailure("not_found", `Pull request #${number} is not on GitHub.`);
      const { checks } = pull.summary;
      return { checks: pull.checks, ...(checks === undefined ? {} : { summary: checks }) };
    },
    "github.pull_files": ({ number, cached }) => (cached ? keptOr(github.kept?.files?.[number]) : (github.files?.[number] ?? [])),
    "github.summary": ({ project_id, kind, number }) =>
      keptHere(project_id) ? own.issue(project_id, number).summary : summaryOf(kind, number),
    "github.create_issue": ({ project_id, title, body, labels, assignees }) =>
      keptHere(project_id) ? own.create(project_id, title, body, labels) : open(project_id, "issue", title, labels, { body, assignees }),
    // Claude's run as the fake claude answers it, labels checked against the project's as the core does.
    "github.write_issue": ({ text, files }) => {
      if (text.trim() === "" && files.length === 0) throw new RpcFailure("bad_request", "Describe the problem first.");
      const known = new Set((github.meta?.labels ?? []).map((label) => label.name));
      return {
        title: "[BUG] Fake issue from a description",
        body: `Written by the fake claude from: ${text.trim()}`,
        labels: [...["bug", "made-up-label"].filter((name) => known.has(name)), "priority: medium"],
      };
    },
    "github.write_issue_stop": () => ({}),
    "github.comment": ({ project_id, number, body }) => {
      if (keptHere(project_id)) return own.comment(project_id, number, body);
      const comment = {
        id: `fake-comment-${nextId++}`,
        author: viewer(),
        created_ms: Date.now(),
        body_html: asHtml(body),
        markdown: body,
        around: aroundOwn(`${repoUrl(project_id)}/issues/${number}#issuecomment-${nextId}`, true),
      };
      const item = github.issues?.[number] ?? github.pulls?.[number];
      item?.timeline.push({ type: "comment", ...comment });
      if (item !== undefined) replaceSummary({ ...item.summary, comments: item.summary.comments + 1, updated_ms: Date.now() });
      return comment;
    },
    "github.set_state": ({ project_id, kind, number, open: reopen, closed_as = "completed", duplicate_of }) => {
      if (keptHere(project_id)) return own.setOpen(project_id, number, reopen, closed_as, duplicate_of);
      const of = duplicate_of === undefined ? undefined : issueLink(duplicate_of);
      const summary: GithubSummary = {
        ...summaryOf(kind, number),
        state: reopen ? "open" : kind === "issue" && closed_as === "completed" ? "completed" : "closed",
        updated_ms: Date.now(),
      };
      replaceSummary(summary);
      const item = (kind === "issue" ? github.issues : github.pulls)?.[number];
      const subject = reopen || closed_as === "completed" ? undefined : closed_as === "not_planned" ? "not planned" : `a duplicate of #${of?.number} ${of?.title}`;
      item?.timeline.push({ type: "event", kind: reopen ? "reopened" : "closed", actor: viewer(), at_ms: Date.now(), ...(subject === undefined ? {} : { subject }) });
      if (item !== undefined && "sub_issues" in item) {
        item.closed_as = reopen ? undefined : closed_as;
        item.duplicate_of = reopen ? undefined : of;
      }
      return summary;
    },
    "github.change": ({ project_id, kind, number, change }) => {
      if (keptHere(project_id)) own.change(project_id, number, change);
      else changeItem(kind, number, change);
      return {};
    },
    "github.outside_allow": outside.allow,
    "github.outside_ask": outside.ask,
    "local_issues.counts": ({ project_id }) => ownCounts(project_id),
    "local_issues.meta": () => own.meta(),
    "local_issues.list": ({ project_id, closed, query, cursor, priority_first }) =>
      pageOf(own.summaries(project_id), { closed, query, cursor, priority_first }),
    "local_issues.issue": ({ project_id, number }) => own.issue(project_id, number),
    "local_issues.summary": ({ project_id, number }) => own.issue(project_id, number).summary,
    "local_issues.follow": ({ project_id, issue: { number, title } }) => {
      const there = own.postedAs(project_id, number, title);
      if (there !== undefined) return summaryOf("issue", there);
      const { summary } = own.issue(project_id, number);
      if (summary.title !== title) throw new RpcFailure("not_found", `There is no issue #${number} on this PC.`);
      return summary;
    },
    "local_issues.comment": ({ project_id, number, body }) => own.comment(project_id, number, body),
    "local_issues.set_state": ({ project_id, number, open: reopen, closed_as, duplicate_of }) =>
      own.setOpen(project_id, number, reopen, closed_as, duplicate_of),
    "local_issues.change": ({ project_id, number, change }) => {
      own.change(project_id, number, change);
      return {};
    },
    "local_issues.post": ({ project_id, number }) => {
      const { summary, markdown } = own.issue(project_id, number);
      const link = open(project_id, "issue", summary.title, summary.labels.map((label) => label.name), { body: markdown });
      own.remove(project_id, number, link.number);
      return link;
    },
    "github.pr_preview": ({ session_id }) => {
      const session = sessionNamed(session_id);
      return (
        github.previews?.[session_id] ?? {
          branch: session.branch ?? "",
          base: "main",
          to_push: [],
          ahead: 0,
          uncommitted: 0,
          title: session.title,
          body: "",
        }
      );
    },
    "github.create_pr": ({ session_id, base, title, body, draft }) => {
      const session = sessionNamed(session_id);
      const link = open(session.project_id, "pull", title, [], { body, base, head: session.branch, draft });
      const linked = { ...session, pull: link };
      sessions = sessions.map((s) => (s.id === session_id ? linked : s));
      changed("session.changed", withUnread(linked));
      return link;
    },
    "github.image": ({ url, full }) => {
      const image = (full ? seed.fullImages?.[url] : undefined) ?? seed.images?.[url];
      if (image === undefined) throw new RpcFailure("not_found", `no image at ${url}`);
      return image;
    },
    "web.image": ({ url }) => {
      const image = seed.images?.[url];
      if (image === undefined) throw new RpcFailure("not_found", `no image at ${url}`);
      return image;
    },
    "draft.list": ({ project_id }) =>
      drafts
        .filter((d) => d.project_id === project_id && d.state === "draft" && !elsewhere(d))
        .sort((a, b) => a.created_ms - b.created_ms),
    "draft.get": ({ draft_id }) => draftNamed(draft_id),
    "draft.create": ({ thread_id, title, body, labels, assignees }) => {
      const thread = threads.find((t) => t.id === thread_id);
      if (thread === undefined) throw new RpcFailure("not_found", "That chat does not exist.");
      const now = Date.now();
      const created: IssueDraft = {
        id: `fake-draft-${nextId++}`,
        project_id: sessionNamed(thread.session_id).project_id,
        thread_id,
        title,
        body,
        labels,
        assignees,
        state: "draft",
        created_ms: now,
        updated_ms: now,
      };
      drafts.push(created);
      return changed("draft.changed", created);
    },
    "draft.update": ({ draft_id, title, body, labels, assignees }) => {
      const draft = { ...openDraft(draft_id), updated_ms: Date.now() };
      if (title !== undefined) draft.title = title;
      if (body !== undefined) draft.body = body;
      if (labels !== undefined) draft.labels = labels;
      if (assignees !== undefined) draft.assignees = assignees;
      return saveDraft(draft);
    },
    "draft.discard": ({ draft_id }) =>
      saveDraft({ ...openDraft(draft_id), state: "discarded", updated_ms: Date.now() }),
    "draft.post": ({ draft_id }) => {
      const draft = openDraft(draft_id);
      const posted = keptHere(draft.project_id)
        ? own.create(draft.project_id, draft.title, draft.body, draft.labels)
        : open(draft.project_id, "issue", draft.title, draft.labels, { body: draft.body, assignees: draft.assignees });
      return saveDraft({ ...draft, state: "posted", posted, updated_ms: Date.now() });
    },
    "work_through.issues": () => pages.issue.filter((s) => s.state === "open"),
    "landing.ask": ({ thread_id, cancel }) => {
      const session = sessions.find((s) => s.id === threads.find((t) => t.id === thread_id)?.session_id);
      if (session?.pull === undefined) throw new RpcFailure("conflict", "This session's branch has no pull request.");
      const now: Landing | undefined = cancel ? undefined : { session_id: session.id, pull: session.pull.number, done: 0, total: 0 };
      landings = [...landings.filter((l) => l.session_id !== session.id), ...(now ? [now] : [])];
      changed("landing.changed", { session_id: session.id, ...(now ? { now } : {}) });
      return { text: `Feresa ${cancel ? "does not merge" : "merges"} #${session.pull.number}.` };
    },
    "landing.list": () => landings,
    "landing.stop": ({ session_id }) => {
      landings = landings.filter((l) => l.session_id !== session_id);
      changed("landing.changed", { session_id });
      return {};
    },
    "landing.output": ({ session_id }) =>
      landings.some((l) => l.session_id === session_id && l.run !== undefined) ? (seed.landingOutput ?? []) : [],
    "landing.cancel": ({ session_id }) => {
      landings = landings.filter((l) => l.session_id !== session_id);
      changed("landing.changed", { session_id });
      return {};
    },
    "after_merge.propose": ({ thread_id, command, why, about, app_paths }) => {
      const project = projects.find(
        (p) => p.id === sessions.find((s) => s.id === threads.find((t) => t.id === thread_id)?.session_id)?.project_id,
      );
      if (project === undefined) throw new RpcFailure("not_found", `no thread ${thread_id}`);
      const older = (a: AfterMerge) =>
        a.project_id === project.id && a.state === "open" && (a.app_paths === undefined) === (app_paths === undefined);
      for (const { id } of afterMerges.filter(older)) closeAfterMerge(id, "replaced");
      const kept = startSettings.get(project.id);
      const before = app_paths === undefined ? kept?.after_merge : kept?.app_install?.command;
      const made: AfterMerge = {
        id: `fake-after-merge-${nextId++}`,
        revision: 1,
        thread_id,
        project_id: project.id,
        project: project.name,
        command,
        why,
        ...(about && app_paths === undefined ? { about } : {}),
        ...(before ? { before } : {}),
        ...(app_paths === undefined ? {} : { app_paths }),
        ...(app_paths !== undefined && kept?.app_install ? { app_paths_before: kept.app_install.paths } : {}),
        state: "open",
      };
      afterMerges.push(made);
      const body = { type: "after_merge_card" as const, suggestion_id: made.id, command, status: "done" as const };
      happens(thread_id, { type: "upsert", item: { id: `fake-item-${nextId++}`, at_ms: Date.now(), body } });
      return made;
    },
    "after_merge.get": ({ id }) => afterMergeNamed(id),
    "after_merge.decide": ({ id, approve }) => {
      const closed = closeAfterMerge(id, approve ? "approved" : "declined");
      const kept = keptSettings(closed.project_id);
      const { command, about, app_paths } = closed;
      const now = app_paths === undefined ? { after_merge: command, after_merge_about: about } : { app_install: { command, paths: app_paths } };
      if (approve) startSettings.set(closed.project_id, { ...kept, ...now });
      return closed;
    },
    "work_through.list": () => works,
    "work_through.start": ({ project_id, issues, at_once }) => {
      const now: WorkThrough = {
        project_id,
        state: "on",
        at_once,
        issues: pages.issue
          .filter((s) => issues.includes(s.number))
          .map(({ kind, number, title, url, labels }, at) => ({
            link: { kind, number, title, url },
            labels,
            state: at < at_once ? "working" : "waiting",
          })),
      };
      works = [...works.filter((w) => w.project_id !== project_id), now];
      changed("work_through.changed", { project_id, now });
      return now;
    },
    "work_through.pick": ({ project_id, how_many, low_too, at_once, without }) => {
      const free = pages.issue.filter((s) => s.state === "open" && s.session_id === undefined && !without.includes(s.number));
      const low = free.filter((s) => s.labels.some((label) => ["priority: low", "rare"].includes(label.name)));
      const offered = low_too ? free : free.filter((s) => !low.includes(s));
      const pick: WorkPick = { ...(how_many === undefined ? {} : { how_many }), low_too, under_way: true, left_out: 0 };
      const begun: WorkThrough = { project_id, state: "proposed", at_once, issues: [], pick };
      const counted = { ...begun, pick: { ...pick, picked_from: offered.length, left_out: free.length - offered.length } };
      const issues = offered.slice(0, how_many ?? 5).map(({ kind, number, title, url, labels }, at): WorkIssue => {
        const together = at % 3 < 2;
        return {
          link: { kind, number, title, url },
          labels,
          state: "waiting",
          why: together && at % 3 === 1 ? "Same code as the one before, so one change does both" : "You run into it every day, and the cause is clear in the code",
          group: {
            number: Math.floor(at / 3) * 2 + (together ? 1 : 2),
            why: together ? "Both change how the list is read" : "Touches nothing the others do",
          },
        };
      });
      const picked: WorkThrough = {
        ...counted,
        issues,
        pick: { ...counted.pick, under_way: false },
        ...(issues.length === 0 ? { held: "No open issue of yours is free." } : {}),
      };
      const next = (from: WorkThrough, to: WorkThrough, then?: () => void) =>
        setTimeout(() => {
          if (!works.includes(from)) return;
          works = works.map((w) => (w === from ? to : w));
          changed("work_through.changed", { project_id, now: to });
          then?.();
        }, STEP_MS);
      works = [...works.filter((w) => w.project_id !== project_id), begun];
      changed("work_through.changed", { project_id, now: begun });
      next(begun, counted, () => next(counted, picked));
      return begun;
    },
    "work_through.start_picked": ({ project_id, issues }) => {
      const list = works.find((w) => w.project_id === project_id && w.state === "proposed");
      if (list === undefined) throw new RpcFailure("conflict", "Claude has not picked any issues.");
      const kept = list.issues.filter((i) => issues.includes(i.link.number));
      const groups = [...new Set(kept.map((i) => i.group?.number))].slice(0, list.at_once);
      const now: WorkThrough = {
        ...list,
        state: "on",
        issues: kept.map((i) => ({ ...i, state: groups.includes(i.group?.number) ? "working" : "waiting" })),
      };
      works = works.map((w) => (w === list ? now : w));
      changed("work_through.changed", { project_id, now });
      return now;
    },
    "work_through.stop": ({ project_id }) => {
      const now = works.find((w) => w.project_id === project_id);
      if (now === undefined) return {};
      const stopped: WorkThrough = { ...now, state: now.issues.some((i) => i.state === "working") ? "stopping" : "ended" };
      works = works.map((w) => (w === now ? stopped : w));
      changed("work_through.changed", { project_id, now: stopped });
      return {};
    },
    "work_through.clear": ({ project_id }) => {
      works = works.filter((w) => w.project_id !== project_id);
      changed("work_through.changed", { project_id });
      return {};
    },
    "skill.propose": () => {
      throw new RpcFailure("bad_request", "Only Claude proposes a skill.");
    },
    "skill.get": ({ skill_id }) => skillNamed(skill_id),
    "skill.file": ({ path }) => {
      const file = seed.skillFiles?.[path];
      if (file === undefined) throw new RpcFailure("not_found", "That file is not in the skill.");
      return file;
    },
    "skill.review": ({ skill_id }) => saveSkill(skill_id, { review: { type: "running", started_ms: Date.now() } }),
    "skill.lock": () => skillLock,
    "skill.set_lock": ({ proof, pin, current_pin, reset }) => {
      if (!skillLock.here) throw new RpcFailure("unavailable", "This PC has no skill lock.");
      const size = [...(pin ?? "")].length;
      if (proof === "pin" && (size < 6 || size > 64)) throw new RpcFailure("bad_request", "A PIN has 6 to 64 characters.");
      if (skillLock.proof === "pin" && !reset) checkPin(current_pin);
      skillLock = { here: true, proof };
      skillPin = pin ?? "";
      pinTries = PIN_TRIES;
      return skillLock;
    },
    "skill.approve": ({ skill_id, pin, place }) => {
      if (skillLock.proof === undefined) throw new RpcFailure("conflict", "Set up how you approve a skill first.");
      if (skillLock.proof === "pin") checkPin(pin);
      return saveSkill(skill_id, { state: "approved", place });
    },
    "skill.reject": ({ skill_id }) => saveSkill(skill_id, { state: "rejected" }),
    "trips.list": () => trips,
    "trips.install": ({ trip_id }) => {
      trips = trips.filter((trip) => trip.id !== trip_id);
      return { after_restart: false };
    },
    "trips.clear": ({ trip_id }) => {
      trips = trips.filter((trip) => trip.id !== trip_id);
      return {};
    },
    "trips.fix": ({ trip_id }) => {
      const session_id = sessions[0]?.id ?? "s-fix";
      trips = trips.map((trip) => (trip.id === trip_id ? { ...trip, fix: { state: "working", session_id } } : trip));
      emit("trips.changed", {});
      return { session_id };
    },
    "trips.fixed": () => {
      throw new RpcFailure("bad_request", "Only Claude says what is fixed.");
    },
    "trips.by_itself": () => ({ on: tripsByItself }),
    "trips.set_by_itself": ({ on }) => {
      tripsByItself = on;
      emit("trips.changed", {});
      return {};
    },
    "device.list": () => devices,
    "device.pair_start": () => savePairing({ until_ms: Date.now() + 120_000, found: [FOUND] }),
    "device.pair_stop": () => savePairing(undefined),
    "device.pair_pick": ({ device_id }) => {
      const device = openPairing().found.find((d) => d.id === device_id);
      if (device === undefined) throw new RpcFailure("not_found", "That device is no longer pairing.");
      return askDigits(device);
    },
    "device.pair_address": () => askDigits(FOUND),
    "device.pair_confirm": ({ same }) => {
      const { confirm, ...pairing } = openPairing();
      if (confirm === undefined) throw new RpcFailure("conflict", "Pick a device first.");
      if (!same) {
        savePairing({ ...pairing, failed: "The digits did not match, so nothing was paired." });
        return {};
      }
      savePairing({ ...pairing, confirm: { ...confirm, confirmed_here: true } });
      setTimeout(() => {
        if (!devices.pairing?.confirm?.confirmed_here) return;
        const others = devices.devices.filter((d) => d.id !== confirm.device.id);
        savePairing(undefined, [...others, { ...confirm.device, kind: "desktop", online: true }]);
      }, STEP_MS);
      return {};
    },
    "device.rename": ({ device_id, name }) => {
      if (device_id === undefined) saveDevices({ ...devices, name });
      else {
        const renamed = { ...deviceNamed(device_id), name };
        saveDevices({ ...devices, devices: devices.devices.map((d) => (d.id === device_id ? renamed : d)) });
      }
      return {};
    },
    "device.set_runs_folder": ({ folder }) => {
      saveDevices({ ...devices, runs_folder: `${folder}\\feresa-runs` });
      return {};
    },
    "device.unpair": ({ device_id }) => {
      const device = deviceNamed(device_id);
      if (moves.some((m) => m.device_id === device_id && movingNow(m)))
        throw new RpcFailure("conflict", `A session is moving to ${device.name}.`);
      saveDevices({ ...devices, devices: devices.devices.filter((d) => d.id !== device_id) });
      return {};
    },
    "device.default_branch": ({ project_id, update }) => {
      const same = { branch: "main", remote: "GitHub", state: { type: "same" as const } };
      const known = defaultBranches[project_id] ?? { here: same, there: same };
      if (!update) return known;
      const brought = (one: DefaultBranch) => (one.state.type === "behind" && one.state.held === undefined ? same : one);
      const now = { here: brought(known.here), there: brought(known.there) };
      defaultBranches = { ...defaultBranches, [project_id]: now };
      return now;
    },
    "device.local_files": ({ project_id, pick }) => {
      let known = localFiles[project_id] ?? { files: [], folders: [], left_out: [], only_there: [] };
      if (pick !== undefined) {
        const files = known.files.map((file) => (file.path === pick ? { ...file, state: "new" as const } : file));
        known = { ...known, files };
        localFiles = { ...localFiles, [project_id]: known };
      }
      return known.missing_project === undefined ? known : { ...known, files: [] };
    },
    "device.send_project": ({ device_id, project_id }) => {
      const known = localFiles[project_id];
      const total = known?.missing_project?.bytes;
      if (known === undefined || total === undefined)
        throw new RpcFailure("conflict", `${deviceNamed(device_id).name} has this project already.`);
      const batch = { count: 1, to: projects.find((p) => p.id === project_id)?.name ?? "", whole_project: true };
      const steps: FilesSentState[] = [
        { type: "packing" },
        ...[0, 0.3, 0.6, 1].map((part) => ({ type: "sending" as const, sent: total * part, total })),
        { type: "placing" },
      ];
      const step = (at: number) => {
        if (at > 0 && filesTo(device_id)?.state.type === "stopped") return;
        const state = steps[at];
        if (state !== undefined) {
          saveFiles(device_id, { ...batch, state });
          return void setTimeout(() => step(at + 1), STEP_MS);
        }
        const { missing_project: _, ...there } = known;
        localFiles = { ...localFiles, [project_id]: there };
        saveFiles(device_id, { ...batch, state: { type: "done", ended_ms: Date.now(), placed: 1, notes: [] } });
      };
      step(0);
      return {};
    },
    "device.send_files": ({ device_id, to, files }) => {
      if (!deviceNamed(device_id).online) throw new RpcFailure("conflict", `${deviceNamed(device_id).name} is off.`);
      const project = to.type === "project" ? to.project_id : undefined;
      const known = project === undefined ? undefined : localFiles[project];
      const bytes = (path: string) => known?.files.find((file) => file.path === path)?.bytes ?? 1_000_000;
      const total = files.reduce((sum, file) => sum + bytes(file.path), 0);
      const name =
        to.type === "project"
          ? (projects.find((p) => p.id === to.project_id)?.name ?? "")
          : to.path.split("\\").findLast((part) => part !== "")!;
      const batch = { count: files.length, to: name };
      const step = (sent: number) => {
        if (sent > 0 && filesTo(device_id)?.state.type !== "sending") return;
        if (sent < total) {
          saveFiles(device_id, { ...batch, state: { type: "sending", sent, total } });
          return void setTimeout(() => step(Math.min(total, sent + total / 4)), STEP_MS);
        }
        if (project !== undefined && known !== undefined) {
          const left = known.files.filter((file) => !files.some((one) => one.path === file.path));
          localFiles = { ...localFiles, [project]: { ...known, files: left } };
        }
        const replaced = files.filter((file) => file.replaces !== undefined);
        const notes = replaced.map((file) => `The old ${file.path} of ${deviceNamed(device_id).name} is in its Recycle Bin.`);
        saveFiles(device_id, { ...batch, state: { type: "done", ended_ms: Date.now(), placed: files.length, notes } });
      };
      step(0);
      return {};
    },
    "device.stop_files": ({ device_id }) => {
      const files = filesTo(device_id);
      if (files?.state.type === "sending" || files?.state.type === "packing") saveFiles(device_id, { ...files, state: { type: "stopped" } });
      return {};
    },
    "device.folders": ({ path = `${THERE}\\Downloads` }) => {
      const folders = FOLDERS_THERE[path];
      if (folders === undefined) throw new RpcFailure("bad_request", `${path} could not be opened.`);
      return { path, folders, places: PLACES_THERE, drives: ["C:\\"] };
    },
    "device.check_ups": () => seed.checkUps ?? [],
    "device.check_up": ({ of }) => {
      const same = (one: CheckedDevice) =>
        one.type === of.type && (one.type !== "paired" || of.type !== "paired" || one.device_id === of.device_id);
      return seed.checkUps?.find((it) => same(it.of)) ?? { of, reached: true };
    },
    "device.watch_tasks": () => deviceTasks,
    "device.stop_task": ({ task_id }) => {
      const stopped = (task: DeviceTask): DeviceTask =>
        task.id === task_id ? { ...task, state: { type: "stopped" }, ended_ms: Date.now() } : task;
      deviceTasks = {
        ...deviceTasks,
        devices: deviceTasks.devices.map((device) => ({ ...device, tasks: device.tasks.map(stopped) })),
      };
      changed("device.tasks_changed", deviceTasks);
      return {};
    },
    "device.run": ({ device }) => {
      throw new RpcFailure("unavailable", `${device} is not online.`);
    },
    "session.move_check": ({ session_id, device_id }) => checkMove(session_id, device_id),
    "session.move": ({ session_id, device_id, thread_id, running, project_folder }) => {
      const check = checkMove(session_id, device_id);
      if (sessionNamed(session_id).place !== undefined || moves.some((m) => m.session_id === session_id && movingNow(m)))
        throw new RpcFailure("conflict", "That session is already moving or has moved.");
      if (check.problem !== undefined) throw new RpcFailure("bad_request", check.problem);
      if (check.running.length > 0 && running === undefined)
        throw new RpcFailure("bad_request", "Something is still running: wait for it or stop it.");
      // Told to stop, it still waits for what only can be waited for, such as another session's turn.
      const endless = running === "wait" ? check.running.find((thing) => !thing.can_wait) : undefined;
      if (endless !== undefined) throw new RpcFailure("bad_request", `${endless.name} does not end by itself.`);
      if (check.missing_project !== undefined && project_folder === undefined)
        throw new RpcFailure("bad_request", "The project is not there yet: say which folder it goes in.");
      const move = saveMove({
        id: `fake-move-${nextId++}`,
        session_id,
        ...(thread_id === undefined ? {} : { thread_id }),
        device_id,
        device: deviceNamed(device_id).name,
        phase: { type: "waiting" },
        left_out: [],
      });
      stepMove(move.id, MOVE_PHASES);
      return move;
    },
    "session.move_cancel": ({ session_id }) => {
      const move = moves.find((m) => m.session_id === session_id);
      if (move?.phase.type !== "waiting") throw new RpcFailure("conflict", "That session is not waiting to move.");
      saveMove({ ...move, phase: { type: "cancelled" } });
      return {};
    },
    "session.take": ({ session_id }) => {
      const coming = moves.find((m) => m.session_id === session_id && m.arriving !== undefined);
      if (coming?.arriving !== undefined && movingNow(coming)) {
        const { title, project, project_id = `fake-project-${nextId++}` } = coming.arriving;
        const now = Date.now();
        if (!projects.some((p) => p.id === project_id)) {
          const folder = `D:\\Repos\\Apps\\${project}`;
          const position = firstPosition(projects);
          const added = { id: project_id, name: project, path: folder, is_git: true, position, collapsed: false, created_ms: now };
          projects.push(added);
          emit("project.changed", added);
        }
        if (!sessions.some((s) => s.id === session_id)) {
          sessions.push({
            id: session_id,
            project_id,
            title,
            workdir: `${projects.find((p) => p.id === project_id)?.path}-worktrees\\${session_id}`,
            pinned: false,
            archived: false,
            status: "idle",
            unread: true,
            position: firstPosition(sessions),
            created_ms: now,
            updated_ms: now,
          });
        }
        const taken = setPlace(session_id, { type: "here" });
        saveMove({ ...coming, phase: { type: "done" } });
        return taken;
      }
      const place = sessionNamed(session_id).place?.type;
      if (place !== "moved" && place !== "arriving")
        throw new RpcFailure("conflict", "That session is already on this device.");
      const leaving = moves.find((m) => m.session_id === session_id && movingNow(m));
      if (leaving !== undefined) saveMove({ ...leaving, phase: { type: "cancelled" } });
      return setPlace(session_id, { type: "here" });
    },
    "move.list": () => moves,
    "browser.visit": ({ url, title, retitles }) => {
      if (retitles) {
        pageVisits = pageVisits.map((v) => (v.url === url ? { ...v, title } : v));
        return {};
      }
      if (!isKept(url)) return {};
      const visits = (pageVisits.find((v) => v.url === url)?.visits ?? 0) + 1;
      pageVisits = [{ url, title, visits, visited_ms: Date.now() }, ...pageVisits.filter((v) => v.url !== url)];
      return {};
    },
    "browser.history": ({ query, before_ms, limit }) =>
      pageVisits
        .filter((v) => v.visited_ms < (before_ms ?? Number.POSITIVE_INFINITY))
        .filter(pageMatches(query ?? ""))
        .sort((a, b) => b.visited_ms - a.visited_ms)
        .slice(0, limit)
        .map(({ url, title, visited_ms }) => ({ url, title, visited_ms })),
    "browser.suggest": ({ query, limit }) => {
      const mostVisited = [...pageVisits].sort((a, b) => b.visits - a.visits || b.visited_ms - a.visited_ms);
      const rank = (url: string) => {
        const at = mostVisited.findIndex((v) => v.url === url);
        return at === -1 ? mostVisited.length : at;
      };
      const matches = pageMatches(query);
      const starred = new Set(bookmarks.map((b) => b.url));
      return [
        ...[...bookmarks].sort((a, b) => rank(a.url) - rank(b.url)),
        ...mostVisited.filter((v) => !starred.has(v.url)),
      ]
        .filter((page) => matches(page) || pageVisits.some((v) => v.url === page.url && matches(v)))
        .slice(0, limit)
        .map(({ url, title }) => ({ url, title, bookmarked: starred.has(url) }));
    },
    "browser.forget": ({ url }) => {
      pageVisits = url === undefined ? [] : pageVisits.filter((v) => v.url !== url);
      if (url === undefined) downloads = [];
      return {};
    },
    "browser.serve": () => ({}),
    "browser.answer": () => ({}),
    "browser.looked": () => ({}),
    "browser.picture": () => ({}),
    "browser.bookmarks": () => bookmarks,
    "browser.set_bookmark": ({ url, title, on }) => {
      if (!on) bookmarks = bookmarks.filter((b) => b.url !== url);
      else if (bookmarks.some((b) => b.url === url))
        bookmarks = bookmarks.map((b) => (b.url === url ? { ...b, title } : b));
      else if (isKept(url)) bookmarks = [...bookmarks, { url, title, created_ms: Date.now() }];
      return bookmarks;
    },
    "browser.downloads": () => [...downloads].sort((a, b) => b.started_ms - a.started_ms),
    "browser.add_download": (download) => {
      downloads = [download, ...downloads.filter((d) => d.id !== download.id)];
      return {};
    },
    "phone.status": () => phone,
    "phone.pair_start": () => phoneChanged({ ...phone, code: fakeCode(nextId++, Date.now() + CODE_MS) }),
    "phone.pair_stop": () => phoneChanged({ ...phone, code: undefined }),
    "phone.remove": ({ phone_id }) => {
      phoneNamed(phone_id);
      return phoneChanged({ ...phone, phones: phone.phones.filter((p) => p.id !== phone_id) });
    },
    "phone.send_files": ({ phone_id, files }) => {
      const { link, files: before } = phoneNamed(phone_id);
      const count = files.length + (before?.state.type === "waiting" ? before.count : 0);
      const total = count * 1_000_000;
      const step = (sent: number) => {
        const now = phone.phones.find((p) => p.id === phone_id)?.files?.state.type;
        if (now !== "waiting" && now !== "sending") return;
        if (sent >= total)
          return void savePhoneFiles(phone_id, { type: "done", ended_ms: Date.now(), placed: count, notes: [] }, count);
        savePhoneFiles(phone_id, { type: "sending", sent, total }, count);
        setTimeout(() => step(sent + total / 4), STEP_MS);
      };
      if (link !== "away") setTimeout(() => step(0), STEP_MS);
      return savePhoneFiles(phone_id, { type: "waiting" }, count);
    },
    "phone.stop_files": ({ phone_id }) => {
      const { files } = phoneNamed(phone_id);
      if (files?.state.type !== "waiting" && files?.state.type !== "sending") return phone;
      return savePhoneFiles(phone_id, { type: "stopped" }, files.count);
    },
    "phone.set_push_key": ({ path, key_id }) => {
      const file_name = path.split(/[\\/]/).pop() ?? path;
      if (!file_name.toLowerCase().endsWith(".p8"))
        throw new RpcFailure("bad_request", `${file_name} is not a push key. Apple's ends in .p8.`);
      if (key_id === undefined && !/^AuthKey_[A-Z0-9]{10}\.p8$/.test(file_name))
        throw new RpcFailure("bad_request", `${file_name} does not say its Key ID. Give it too.`);
      return phoneChanged({ ...phone, push_key: { file_name } });
    },
    "phone.test_push": () => {
      if (phone.push_key === undefined) throw new RpcFailure("bad_request", "Choose a push key first.");
      if (phone.push_key.problem !== undefined) throw new RpcFailure("unavailable", phone.push_key.problem);
      return {};
    },
    // Only stops this connection receiving the thread's events; the chat itself stays.
    "thread.close": ({ thread_id }) => {
      subscribed.delete(thread_id);
      return {};
    },
  };

  return {
    calls,
    subscribed,
    state,
    setState,
    changeFile(path, text) {
      if (text === undefined) files.delete(path);
      else files.set(path, text);
    },
    phoneScans(name = "iPhone") {
      if (phone.code === undefined || phone.code.expires_ms <= Date.now()) return;
      const now = Date.now();
      const paired: PairedPhone = { id: `fake-phone-${nextId++}`, name, paired_ms: now, last_seen_ms: now, link: "same_network" };
      phoneChanged({ ...phone, code: undefined, phones: [...phone.phones, paired] });
    },
    async request(method, params) {
      calls.push({ method, params: structuredClone(params) });
      const answer = answers[method];
      if (answer === undefined) throw new RpcFailure("unavailable", `the fake core does not answer ${method}`);
      // A copy, as a real reply arrives as fresh JSON the caller may change.
      return structuredClone(answer(params));
    },
    on(event, handler) {
      const entries = listeners.get(event) ?? new Set();
      listeners.set(event, entries);
      const entry = { handler };
      entries.add(entry);
      return () => {
        entries.delete(entry);
      };
    },
    emit,
  };
}
