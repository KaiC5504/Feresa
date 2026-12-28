import type { PageSound } from "../browser/shell";
import { pagesFocused } from "../shell/focus";
import { type Accessor, batch, createEffect, createMemo, createRoot, createSignal, on, onCleanup } from "solid-js";
import { chatDraftKey, moveDraft, type Returned, takeDraft } from "../chat/drafts";
import { latestMeta, rememberPick } from "../chat/metaCache";
import { createStandInStore, firstTitle } from "../chat/standIn";
import { seedFirstMessage, type ThreadStore } from "../chat/threadStore";
import { type Connection, NotConnected, RpcFailure } from "../client/connection";
import { isLocal, issuesOf, sameItem, startTextFor, withSkill } from "../github/links";
import type { StartOn } from "../devices/startOn";
import type { AppKind } from "../protocol/AppKind";
import type { AgentKind } from "../protocol/AgentKind";
import type { DeleteCheck } from "../protocol/DeleteCheck";
import type { FileAttachment } from "../protocol/FileAttachment";
import type { GithubKind } from "../protocol/GithubKind";
import type { GithubLink } from "../protocol/GithubLink";
import type { ImageInput } from "../protocol/ImageInput";
import type { MadeSize } from "../protocol/MadeSize";
import type { Methods } from "../protocol/methods";
import type { Move } from "../protocol/Move";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import type { SessionDeleteParams } from "../protocol/SessionDeleteParams";
import type { SlashCommand } from "../protocol/SlashCommand";
import type { StartSettings } from "../protocol/StartSettings";
import type { Terminal } from "../protocol/Terminal";
import type { Thread } from "../protocol/Thread";
import type { ThreadMeta } from "../protocol/ThreadMeta";
import type { UntrackedEntry } from "../protocol/UntrackedEntry";
import { type Activity, createActivity } from "./idle";
import { createJournal, mergeReply } from "./journal";
import { firstPosition, reorder } from "./order";
import { createProjects } from "./projects";
import {
  comingRows,
  createSessions,
  firstSession,
  groupSessions,
  isArriving,
  isComingProject,
  type Elsewhere,
  NOWHERE,
  type SessionGroups,
} from "./sessions";
import { createTabMemory, type FileNote, nextFront, orderTabs, parseTabKey as parseKey, sameTab, type TabRef, tabKey } from "./tabs";
import { createThreads, type Loading } from "./threads";

export type { TabRef } from "./tabs";
export type { Loading } from "./threads";

/**
 * What the GitHub page shows: one project's list of `kind`, or an item opened in place of it, or a
 * form. `new_pull` asks which session's branch first; `{ newPull }` is the form for that session.
 */
export type GithubView = {
  projectId: string;
  kind: GithubKind;
  /** `local` for an issue kept on this PC. */
  open?: { kind: GithubKind; number: number; local?: boolean };
  form?: "new_issue" | "new_pull" | { newPull: string };
};

export interface DeleteOptions {
  deleteBranch: boolean;
  /** Whatever would be lost, when git could not tell what that is. */
  force?: boolean;
  /** The delete check whose losses the owner agreed to; the core refuses to lose anything else. */
  agreed?: string;
}

export interface AppState {
  connection: Connection["state"];
  /** True once the connection has been open, so a later drop reads as reconnecting. */
  everOpen: Accessor<boolean>;
  lists: Accessor<Loading>;
  projects: Accessor<Project[]>;
  /** The projects as the sidebar lists them: with one still being sent here, by its name. */
  listedProjects: Accessor<Project[]>;
  /** The sessions, with those on their way here. */
  sessions: Accessor<Session[]>;
  groups: Accessor<SessionGroups>;
  /** What the sidebar shows in the parts of other devices, sessions still being started there included. */
  elsewhere: Elsewhere;
  selectedProject: Accessor<Project | undefined>;
  selectedSession: Accessor<Session | undefined>;
  /** Whether the selected session's chats are loaded. */
  tabsLoading: Accessor<Loading | undefined>;
  /** The selected session's open tabs, in strip order. */
  tabs: Accessor<TabRef[]>;
  /** The selected session's chats that are not open as tabs, most recent first. */
  closedTabs: Accessor<Thread[]>;
  frontTab: Accessor<TabRef | undefined>;
  /**
   * The tab in view: the front one, or the one before it while the selected session's chats first
   * load, so the message box is not swapped for a loading state for those frames. A page that is
   * covered is not in view, and neither is any tab of a session still arriving.
   */
  shownTab: Accessor<TabRef | undefined>;
  thread(threadId: string): Thread | undefined;
  terminal(terminalId: string): Terminal | undefined;
  /** Whether the owner has not seen the chat since an alert. */
  unreadChat(threadId: string): boolean;
  /** Whether the owner has this chat in front of them and is there; tracked, it runs again when they are back. */
  isReading(threadId: string): boolean;
  /** Sessions with a chat the owner has not seen since an alert. */
  unreadSessions: Accessor<Set<string>>;
  windowFocused: Accessor<boolean>;
  /** True while something covers the chats, such as the start page: the chat in front is not seen. */
  covered: Accessor<boolean>;
  /** The GitHub page while it fills the island; selecting a session leaves it. */
  github: Accessor<GithubView | undefined>;
  /**
   * Shows the GitHub page. What is not given comes from the page as it is, else from the last project
   * and kind shown; an item or form is shown only when asked for.
   */
  showGithub(view?: Partial<GithubView>): void;
  /** Whether the Phone page fills the island; it and the GitHub page take each other's place. */
  phone: Accessor<boolean>;
  showPhone(shown?: boolean): void;
  /** The issue or pull request the open start page starts from. */
  startFrom: Accessor<GithubLink | undefined>;
  setStartFrom(from?: GithubLink): void;
  reload(): Promise<void>;
  addProject(path: string): Promise<void>;
  startSettings(projectId: string): Promise<{ settings: StartSettings; commands: SlashCommand[] }>;
  setStartSettings(projectId: string, skill: string | undefined, files: string[]): Promise<void>;
  /** What a folder of the project, `""` for its own, holds that git does not track. */
  untracked(projectId: string, folder: string): Promise<UntrackedEntry[]>;
  /** The unsaved work in its sessions' temp files, which go with it. */
  removeProjectCheck(projectId: string): Promise<DeleteCheck>;
  /** `agreed` names the check whose losses the owner agreed to. */
  removeProject(projectId: string, agreed?: string): Promise<void>;
  /**
   * Shows the new session and its first chat at once, with the message sent, as stand-ins for the
   * ones the core then makes. `made` resolves once they have taken the stand-ins' place, with `sent`,
   * the first message on its way; it fails, and the stand-ins go, when the core could not make them.
   */
  startSession(
    projectId: string,
    start: SessionStart,
  ): { sessionId: string; threadId: string; made: Promise<{ sessionId: string; threadId: string; sent: Promise<void> }> };
  /** Whether the session or chat is a stand-in for one the core is still making. */
  standIn(id: string): boolean;
  /** The store of a stand-in chat. */
  standInStore(threadId: string): ThreadStore | undefined;
  /**
   * Starts each issue in a session of its own, or all of them in one, each with its first message,
   * without showing any of them. An issue that fails does not stop the rest; resolves to those.
   */
  startIssues(
    projectId: string,
    issues: GithubLink[],
    together: boolean,
    picks: IssuePicks,
    onUnsent: Unsent,
  ): Promise<StartFailure[]>;
  /** A session a start made but not its first chat; starting its issues again uses or replaces it. */
  leftover(sessionId: string): boolean;
  renameSession(sessionId: string, title: string): Promise<void>;
  pinSession(sessionId: string, pinned: boolean): Promise<void>;
  /** Puts one list's sessions (a project's, or the pinned) in this order, at once and in the core. */
  reorderSessions(sessionIds: string[]): Promise<void>;
  reorderProjects(projectIds: string[]): Promise<void>;
  /** Folds a project's sessions away under its folder row, or shows them again. */
  collapseProject(projectId: string, collapsed: boolean): Promise<void>;
  archiveSession(sessionId: string, archived?: boolean): Promise<void>;
  /**
   * Takes the session out of the lists at once, then has the core delete it; it comes back when the
   * core would not. Answers why the branch that was to go is still there, if it is.
   */
  deleteSession(sessionId: string, options?: DeleteOptions): Promise<string | undefined>;
  /** How many deleted sessions the core has not answered for yet. */
  beingDeleted: Accessor<number>;
  /** What deleting the session would lose. */
  deleteCheck(sessionId: string): Promise<DeleteCheck>;
  /** The sizes of the folders in the check's `made`; counting them can take seconds. */
  madeSizes(sessionId: string): Promise<MadeSize[]>;
  newChat(sessionId: string, agent: AgentKind): Promise<void>;
  /** Makes a chat that goes on from a reply, in a session of its own or beside the first, and puts it in front. */
  forkChat(threadId: string, itemId: string, newSession: boolean): Promise<void>;
  renameChat(threadId: string, title: string): Promise<void>;
  /** Selects the session and puts the chat in front; false when either is gone. */
  showChat(sessionId: string, threadId: string): boolean;
  markRead(threadId: string): void;
  selectSession(sessionId: string): void;
  selectProject(projectId: string): void;
  /** On an SSH host when one is named, which has a tab from the start. */
  openTerminal(sessionId: string, host?: string): Promise<void>;
  /** Runs a file of the session's folder in a terminal of its own; false where the core is too old to. */
  runFile(sessionId: string, path: string): Promise<boolean>;
  /** The host of a tab that is still on the way to it. */
  hostOnTheWay(id: string): string | undefined;
  openDiff(sessionId: string, path: string): void;
  /** Opens an agent's work as a tab; `itemId` is the item it has in the chat that started it. */
  openAgent(threadId: string, itemId: string, name: string): void;
  /** What an agent's tab is called. */
  agentName(tab: { thread: string; id: string }): string;
  /** `path` is from the session's folder; `behind` leaves the front as it is. */
  openFile(sessionId: string, path: string, opts?: { note?: FileNote; behind?: boolean }): void;
  /** What a chat asked the owner to do in an open file. */
  fileNote(sessionId: string, path: string): FileNote | undefined;
  dropFileNote(sessionId: string, path: string): void;
  /** `behind` leaves the front as it is. */
  openSimulator(sessionId: string, opts?: { behind?: boolean }): void;
  /** Whether a session that is not archived has a Simulator tab. */
  hasSimulator(sessionId: string): boolean;
  /** Puts the device's screen in the session's Screen tab, opening that where there is none. */
  openScreen(sessionId: string, deviceId: string, opts?: { behind?: boolean }): void;
  /** The device whose screen the Screen tab of a session that is not archived shows. */
  screenOf(sessionId: string): string | undefined;
  /** Opens the session's App tab; `behind` leaves the front as it is. */
  openApp(sessionId: string, app: AppKind, opts?: { behind?: boolean }): void;
  /** What the App tab of a session that is not archived is for. */
  appOf(sessionId: string): AppKind | undefined;
  /** The sessions with an App tab. */
  appsShown(): string[];
  /** The devices whose screens the sessions show. */
  screensShown(): string[];
  selectTab(tab: TabRef): void;
  /**
   * Closing a terminal's tab closes the terminal; a chat's tab only hides the chat. A page in front
   * goes back to the tab it stands behind, such as the page that opened it, and an agent to its chat.
   */
  /** `sessionId` is for a file outside the session in view. */
  closeTab(tab: TabRef, sessionId?: string): void;
  /**
   * Opens a web page as a tab at the end of the strip, or right after the tab with the key `after`,
   * and answers its id. Those opened `behind` one tab stand after it in the order they were opened.
   * Without an address it is a new page. The shell names its own pop-ups with `id`. Does nothing in
   * a session still being made or on its way here.
   */
  openPage(sessionId: string, address?: string, opts?: { id?: string; behind?: boolean; after?: string }): string;
  /** A page open as a tab in any session, as remembered. */
  page(id: string): { sessionId: string; url: string; title: string; sound?: PageSound } | undefined;
  /** The pages open as tabs in one session. */
  pagesOf(sessionId: string): { id: string; url: string; title: string }[];
  /** Whether the page is still a tab of a session that is not archived. */
  hasPage(id: string): boolean;
  setPage(id: string, change: { url?: string; title?: string }): void;
  setPageSound(id: string, sound: PageSound): void;
  /** Brings a closed chat back as a tab. */
  openTab(threadId: string): void;
  retryTabs(): void;
}

export type SessionStart = {
  worktree: boolean;
  agent: AgentKind;
  text: string;
  images: ImageInput[];
  mentions: string[];
  attachments?: FileAttachment[];
  /** What the start page picked; sent ahead of the message where it differs from what the chat starts on. */
  model?: string;
  effort?: string;
  mode?: string;
  /** Starts the session from an issue or pull request, in a worktree of its own. */
  from?: GithubLink;
  /** Starts it on another device. */
  on?: StartOn;
  /** What the start page's pickers showed, for the chat until the core has made it. */
  meta?: ThreadMeta;
};

/** What the chats of a start without the start page begin on: what the start page would have opened with. */
export type IssuePicks = { agent: AgentKind; model?: string; effort?: string; mode?: string };

export type StartFailure = { link: GithubLink; message: string };

/** A first message that did not go, for the window to hand back to its chat. */
export type Unsent = (threadId: string, text: string, error: unknown) => void;

const SESSION_KEY = "feresa.session";
const GITHUB_KEY = "feresa.github";

function rememberedGithub(): { projectId?: string; kind?: GithubKind } {
  try {
    const saved = JSON.parse(localStorage.getItem(GITHUB_KEY) ?? "{}") as { projectId?: unknown; kind?: unknown };
    return {
      projectId: typeof saved.projectId === "string" ? saved.projectId : undefined,
      kind: saved.kind === "issue" || saved.kind === "pull" ? saved.kind : undefined,
    };
  } catch {
    return {};
  }
}

/** The kind of list an item or form belongs to, when the view does not say. */
function kindOf(view: Partial<GithubView>): GithubKind | undefined {
  if (view.open !== undefined) return view.open.kind;
  if (view.form === "new_issue") return "issue";
  if (view.form !== undefined) return "pull";
  return undefined;
}

/** A failed request in words the owner can act on. */
export function messageOf(error: unknown): string {
  if (error instanceof NotConnected)
    return "Feresa's core is not answering. Wait for it to reconnect, then try again.";
  if (error instanceof Error && error.message !== "") return error.message;
  return "Something went wrong. Try again.";
}

/** A start the core could not make: whether its chat was on screen, and what was sent or typed in it after the first message. */
export class StartFailed extends Error {
  constructor(
    error: unknown,
    readonly shown: boolean,
    readonly after: Returned[],
  ) {
    super(messageOf(error), { cause: error });
  }
}

/**
 * What reaches an agent. GitHub writes stay out: the core answers `unavailable` when `gh` or a push
 * fails, and one cut off mid-flight may already be on GitHub, so going again could post it twice.
 */
const SENDS: ReadonlySet<keyof Methods> = new Set<keyof Methods>([
  "thread.send",
  "thread.send_now",
  "thread.stop",
  "thread.stop_task",
  "thread.retry",
  "thread.set_model",
  "thread.set_mode",
  "thread.answer_approval",
  "thread.answer_question",
  "thread.answer_plan",
]);

/** How long what reaches an agent waits for a core that is away, such as through an update's swap. */
const HOLD_MS = 10_000;
const reconnecting = (whose: string) => `${whose} is reconnecting. Send again once it is back.`;

/** Resolves true once `ready` holds, or false when `within` ms pass first. */
function until(conn: Connection, ready: (state: ReturnType<Connection["state"]>) => boolean, within: number) {
  if (ready(conn.state())) return Promise.resolve(true);
  return new Promise<boolean>((resolve) =>
    createRoot((dispose) => {
      const finish = (held: boolean) => {
        clearTimeout(timer);
        dispose();
        resolve(held);
      };
      const timer = setTimeout(() => finish(false), Math.max(0, within));
      createEffect(() => ready(conn.state()) && finish(true));
    }),
  );
}

/**
 * The connection the chat is given: what would reach an agent, made while the core is away, waits
 * for it to come back and goes once, or fails after 10 s. A core that is handing over refuses with
 * `unavailable` or has already closed the connection; neither took the request, so it goes again
 * to the core that answers next. `device` names the one whose core it is, when that is another: there a
 * lost connection does not mean that its core is gone, so what was under way may have arrived.
 */
export function holdSends(conn: Connection, device?: () => string): Connection {
  const failure = () => new RpcFailure("unavailable", reconnecting(device?.() ?? "Feresa's core"));
  return {
    state: conn.state,
    on: (event, handler) => conn.on(event, handler),
    changeOver: conn.changeOver,
    async request(method, params) {
      if (!SENDS.has(method)) return conn.request(method, params);
      const deadline = Date.now() + HOLD_MS;
      for (;;) {
        if (!(await until(conn, (state) => state === "open", deadline - Date.now()))) throw failure();
        try {
          return await conn.request(method, params);
        } catch (error) {
          if (!(error instanceof RpcFailure && error.code === "unavailable")) throw error;
          if (device !== undefined && error instanceof NotConnected)
            throw new Error(`${device()} went away before it answered. Look in the chat whether this arrived before you send it again.`);
          // The refusing core may not have closed the connection yet; the next one answers on a new one.
          if (!(await until(conn, (state) => state !== "open", deadline - Date.now()))) throw failure();
        }
      }
    },
  };
}

/**
 * `moves` are those under way: `arrivals` bring sessions to this device, `departures` take them from it.
 * `afar` is what the owner's other devices bring: `onReread` tells of sessions whose chats have to
 * be read again, and `make` starts a session on one of them.
 */
export function createAppState(
  conn: Connection,
  covered: Accessor<boolean> = () => false,
  activity: Activity = createActivity(),
  moves: { arrivals: Accessor<Move[]>; departures: Accessor<Move[]> } = { arrivals: () => [], departures: () => [] },
  afar: {
    onReread(handler: (sessionIds: string[]) => void): () => void;
    make(projectId: string, on: StartOn, worktree: boolean, from?: GithubLink): Promise<{ session: Session; conn: Connection }>;
    elsewhere?: Elsewhere;
  } = { onReread: () => () => {}, make: () => Promise.reject(new Error("No other device is paired.")) },
): AppState {
  const sends = holdSends(conn);
  const projects = createProjects();
  const sessions = createSessions();
  const threads = createThreads();
  const tabMemory = createTabMemory();
  const [terminals, setTerminals] = createSignal<Record<string, Terminal[]>>({});
  const [onTheWay, setOnTheWay] = createSignal<{ id: string; sessionId: string; host: string }[]>([]);
  let hostsAsked = 0;
  const terminalsOf = (sessionId: string) => terminals()[sessionId] ?? [];
  const journal = { projects: createJournal(), sessions: createJournal(), threads: createJournal() };
  const [lists, setLists] = createSignal<Loading>({ state: "loading" });
  const [everOpen, setEverOpen] = createSignal(false);
  const [ownFocused, setOwnFocused] = createSignal(document.hasFocus());
  const windowFocused = createMemo(() => ownFocused() || pagesFocused());
  const [wanted, setWanted] = createSignal<{ projectId?: string; sessionId?: string }>({
    sessionId: localStorage.getItem(SESSION_KEY) ?? undefined,
  });
  const [githubWanted, setGithubWanted] = createSignal<Partial<GithubView>>();
  const [phone, setPhone] = createSignal(false);
  const [startFrom, setStartFrom] = createSignal<GithubLink>();
  let lastGithub = rememberedGithub();

  // A project asked for by name is kept while it exists; otherwise the last one shown, else the first
  // on GitHub, else the first whose issues are kept here.
  const github = createMemo((): GithubView | undefined => {
    const want = githubWanted();
    if (want === undefined) return undefined;
    const all = projects.list();
    const projectId =
      (all.some((p) => p.id === want.projectId) ? want.projectId : undefined) ??
      all.find((p) => p.id === lastGithub.projectId)?.id ??
      all.find((p) => p.github !== undefined)?.id ??
      all[0]?.id ??
      "";
    const view: GithubView = { projectId, kind: want.kind ?? kindOf(want) ?? lastGithub.kind ?? "issue" };
    if (want.open !== undefined) view.open = want.open;
    if (want.form !== undefined) view.form = want.form;
    return view;
  });
  createEffect(
    on(github, (view) => {
      if (view === undefined || view.projectId === "") return;
      if (view.projectId === lastGithub.projectId && view.kind === lastGithub.kind) return;
      lastGithub = { projectId: view.projectId, kind: view.kind };
      try {
        localStorage.setItem(GITHUB_KEY, JSON.stringify(lastGithub));
      } catch {
        // A full or blocked storage only forgets the pick for the next start.
      }
    }),
  );
  const isCovered = () => covered() || github() !== undefined || phone();
  const leavePages = () =>
    batch(() => {
      setGithubWanted();
      setPhone(false);
    });

  // Starts under way, each shown as a stand-in session and chat from the frame Send is pressed. The
  // session the core makes stays out of the lists until it takes its stand-in's place: while it is
  // being made, any new session in the project is held back; once named, only it.
  type StandIn = { sessionId: string; threadId: string; on?: string; open(): ThreadStore };
  const standInSessions = new Map<string, StandIn>();
  const standInChats = new Map<string, StandIn>();
  // Another start in the same project may finish first; what it made is no longer anyone's to hold.
  // Only changed together with `held`, which the lists follow.
  const handedOver = new Set<string>();
  type Held = { projectId: string; known: ReadonlySet<string> } | { made: string };
  const [held, setHeld] = createSignal<ReadonlyMap<string, Held>>(new Map());
  const hold = (standInId: string, what?: Held) =>
    setHeld((now) => {
      const next = new Map(now);
      if (what === undefined) next.delete(standInId);
      else next.set(standInId, what);
      return next;
    });
  const coming = createMemo(() => comingRows(moves.arrivals(), projects.list(), sessions.list()));
  const listedProjects = createMemo(() =>
    coming().projects.length === 0 ? projects.list() : [...projects.list(), ...coming().projects],
  );
  // By session, the device it is leaving for. One whose move only waits is still itself, and can call it off.
  const leaving = createMemo(
    () => new Map(moves.departures().flatMap((m) => (m.phase.type === "waiting" ? [] : [[m.session_id, m.device]]))),
    undefined,
    { equals: (a, b) => a.size === b.size && [...a].every(([id, device]) => b.get(id) === device) },
  );
  /** The core writes "moved" before the other device has answered; until it has, the session is on its way. */
  const onItsWay = (session: Session): Session => {
    const device = leaving().get(session.id);
    return device === undefined ? session : { ...session, place: { type: "moving", device } };
  };
  // Sessions the owner deleted that the core has not answered for yet.
  const [deleting, setDeleting] = createSignal<ReadonlyMap<string, Promise<unknown>>>(new Map());
  const setGoing = (sessionId: string, answer?: Promise<unknown>) =>
    setDeleting((now) => {
      const next = new Map(now);
      if (answer === undefined) next.delete(sessionId);
      else next.set(sessionId, answer);
      return next;
    });
  const shownSessions = createMemo(() => {
    const here = leaving().size === 0 ? heldBack() : heldBack().map(onItsWay);
    return coming().sessions.length === 0 ? here : [...here, ...coming().sessions];
  });
  function heldBack() {
    const holds = [...held().values()];
    const going = deleting();
    const left = going.size === 0 ? sessions.list() : sessions.list().filter((s) => !going.has(s.id));
    if (holds.length === 0) return left;
    return left.filter(
      (s) =>
        !holds.some((h) =>
          "made" in h
            ? h.made === s.id
            : h.projectId === s.project_id && !h.known.has(s.id) && !standInSessions.has(s.id) && !handedOver.has(s.id),
        ),
    );
  }

  const { partOf, onlyOn } = afar.elsewhere ?? NOWHERE;
  const elsewhere: Elsewhere = { partOf: (session) => standInSessions.get(session.id)?.on ?? partOf(session), onlyOn };
  const groups = createMemo(() => groupSessions(listedProjects(), shownSessions(), undefined, elsewhere));

  // What is shown: the wanted session while it exists, else the first one of its project, else the first of all.
  const selection = createMemo((): { projectId?: string; sessionId?: string } => {
    if (lists().state !== "ready") return {};
    const want = wanted();
    const hit = shownSessions().find((s) => s.id === want.sessionId && !s.archived);
    if (hit !== undefined && listedProjects().some((p) => p.id === hit.project_id))
      return { projectId: hit.project_id, sessionId: hit.id };
    if (want.projectId !== undefined && projects.list().some((p) => p.id === want.projectId))
      return { projectId: want.projectId, sessionId: firstSession(groups(), want.projectId)?.id };
    const first = firstSession(groups());
    if (first !== undefined) return { projectId: first.project_id, sessionId: first.id };
    return { projectId: groups().projects.find((g) => !isComingProject(g.project.id))?.project.id };
  });
  const selectedSessionId = createMemo(() => selection().sessionId);
  const selectedProjectId = createMemo(() => selection().projectId);
  const selectedSession = () => shownSessions().find((s) => s.id === selectedSessionId());
  const selectedProject = () => projects.list().find((p) => p.id === selectedProjectId());
  // A session picked in place of one that is gone is kept, so one landing at the top later does not
  // take its place. A wanted session only held back while a start is made is still waited for.
  createEffect(() => {
    const now = selection();
    const want = wanted();
    if (now.sessionId === undefined || now.sessionId === want.sessionId) return;
    const there = sessions
      .list()
      .some((s) => s.id === want.sessionId && !s.archived && projects.list().some((p) => p.id === s.project_id));
    if (!there) setWanted(now);
  });

  // Only the newest reload's replies are applied, so a reconnect flap or a retry cannot step back.
  let reloads = 0;
  const reloadWaiters: (() => void)[] = [];
  async function reload() {
    const mine = ++reloads;
    const marks = { projects: journal.projects.now(), sessions: journal.sessions.now() };
    try {
      const [projectList, sessionList] = await Promise.all([
        conn.request("project.list", {}),
        conn.request("session.list", {}),
      ]);
      if (mine !== reloads) return;
      batch(() => {
        const touched = {
          projects: journal.projects.since(marks.projects),
          sessions: journal.sessions.since(marks.sessions),
        };
        const merged = {
          projects: mergeReply(projects.list(), projectList, touched.projects),
          sessions: mergeReply(sessions.list(), sessionList, touched.sessions),
        };
        projects.set(keepAheadAll("projects", projects.list(), merged.projects, touched.projects));
        const standing = sessions.list().filter((s) => standInSessions.has(s.id));
        sessions.set([...keepAheadAll("sessions", sessions.list(), merged.sessions, touched.sessions), ...standing]);
        threads.stale();
        setLists({ state: "ready" });
      });
      for (const done of reloadWaiters.splice(0)) done();
      const id = selectedSessionId();
      if (id !== undefined) void openSession(id);
    } catch (error) {
      // After a reconnect the lists already shown stay: the next reconnect loads them again.
      if (mine === reloads && lists().state !== "ready") setLists({ state: "failed", message: messageOf(error) });
    }
  }

  // A session being started gets its first chat from the start, not from opening it empty. Its
  // project is marked until the core names the session.
  const starting = new Set<string>();
  const startingIn = (sessionId: string) => {
    const projectId = sessions.list().find((s) => s.id === sessionId)?.project_id;
    return starting.has(sessionId) || (projectId !== undefined && starting.has(projectId));
  };
  // Sessions whose first chat could not be made. A later start linking exactly the same uses one;
  // one that shares only some of its issues is deleted first, so no issue ends up in two sessions.
  const [unstarted, setUnstarted] = createSignal<ReadonlySet<string>>(new Set());
  const leftover = (sessionId: string) => unstarted().has(sessionId) && threads.list(sessionId).length === 0;

  const chatLists = new Map<string, number>();
  async function openSession(sessionId: string) {
    // Its chats are on their way too: they are read once it is here.
    if (isArriving(shownSessions().find((s) => s.id === sessionId))) return;
    if (standInSessions.has(sessionId)) return threads.setStatus(sessionId, { state: "ready" });
    const status = threads.status(sessionId)?.state;
    if (status === "loading" || status === "ready") return;
    threads.setStatus(sessionId, { state: "loading" });
    const mine = (chatLists.get(sessionId) ?? 0) + 1;
    chatLists.set(sessionId, mine);
    const mark = journal.threads.now();
    try {
      const [list, terminalList] = await Promise.all([
        conn.request("thread.list", { session_id: sessionId }),
        // The chats are what the session is for; without its terminals it still opens.
        conn.request("terminal.list", { session_id: sessionId }).catch(() => terminalsOf(sessionId)),
      ]);
      if (chatLists.get(sessionId) !== mine || !sessions.list().some((s) => s.id === sessionId)) return;
      setTerminals((all) => ({ ...all, [sessionId]: terminalList }));
      threads.loaded(sessionId, list, journal.threads.since(mark));
      // A start that could not make its chat leaves the session for its retry to use.
      const elsewhere = sessions.list().find((s) => s.id === sessionId)?.place !== undefined;
      if (threads.list(sessionId).length === 0 && !elsewhere && !startingIn(sessionId) && !unstarted().has(sessionId))
        await newChat(sessionId, "claude");
    } catch (error) {
      if (chatLists.get(sessionId) === mine)
        threads.setStatus(sessionId, { state: "failed", message: messageOf(error) });
    }
  }

  /** Sends a change and applies its reply, unless an event already said something newer about it. */
  async function change<T extends { id: string }>(
    kind: keyof typeof journal,
    send: () => Promise<T>,
    apply: (result: T) => void,
  ): Promise<T> {
    const mark = journal[kind].now();
    const result = await send();
    if (!journal[kind].since(mark)(result.id)) apply(result);
    return result;
  }

  function forgetSession(sessionId: string) {
    const session = sessions.list().find((s) => s.id === sessionId);
    journal.sessions.touch(sessionId);
    for (const thread of threads.list(sessionId)) journal.threads.touch(thread.id);
    batch(() => {
      if (session !== undefined && selectedSessionId() === sessionId) setWanted({ projectId: session.project_id });
      sessions.drop(sessionId);
      dropSessionTabs(sessionId);
    });
  }

  // The core sends no events for a removed project's sessions, so they are marked here as gone too.
  function forgetProject(projectId: string) {
    journal.projects.touch(projectId);
    batch(() => {
      projects.drop(projectId);
      for (const id of sessions.dropProject(projectId)) {
        journal.sessions.touch(id);
        for (const thread of threads.list(id)) journal.threads.touch(thread.id);
        dropSessionTabs(id);
      }
    });
  }

  function dropSessionTabs(sessionId: string) {
    threads.dropSession(sessionId);
    tabMemory.dropSession(sessionId);
    setTerminals(({ [sessionId]: _, ...rest }) => rest);
  }

  function upsertTerminal(terminal: Terminal) {
    setTerminals((all) => {
      const list = all[terminal.session_id] ?? [];
      const next = list.some((t) => t.id === terminal.id)
        ? list.map((t) => (t.id === terminal.id ? terminal : t))
        : [...list, terminal];
      return { ...all, [terminal.session_id]: next };
    });
  }

  function dropTerminal(terminalId: string) {
    setTerminals((all) => {
      const next: Record<string, Terminal[]> = {};
      for (const [id, list] of Object.entries(all)) next[id] = list.filter((t) => t.id !== terminalId);
      return next;
    });
  }

  const tabsOf = (sessionId: string): TabRef[] => [
    ...orderTabs(sessionId, threads.list(sessionId), terminalsOf(sessionId), tabMemory.entry(sessionId)),
    ...onTheWay().filter((one) => one.sessionId === sessionId).map(({ id }): TabRef => ({ kind: "host", id })),
  ];
  const frontOf = (sessionId: string): TabRef | undefined => {
    const tabs = tabsOf(sessionId);
    const wanted = tabMemory.entry(sessionId)?.front;
    const front = tabs.find((t) => wanted !== undefined && sameTab(t, parseKey(wanted)));
    if (front !== undefined) return front;
    // Pages, the simulator, the screen and the app are known before the chats are: until those are in, one would load in place of the chat in front.
    return threads.status(sessionId)?.state === "ready" ? tabs[0] : tabs.find((t) => t.kind !== "page" && t.kind !== "simulator" && t.kind !== "screen" && t.kind !== "app");
  };
  const closedOf = (sessionId: string) => {
    const closed = new Set(tabMemory.entry(sessionId)?.closed ?? []);
    return threads
      .list(sessionId)
      .filter((t) => closed.has(`chat:${t.id}`))
      .sort((a, b) => b.updated_ms - a.updated_ms);
  };
  /** The session a tab belongs to; a diff's or file's is the selected one. */
  let standIns = 0;
  const sessionOfTab = (tab: TabRef) => {
    if (tab.kind === "chat") return threads.find(tab.id)?.session_id;
    if (tab.kind === "terminal") return findTerminal(tab.id)?.session_id;
    if (tab.kind === "page") return tabMemory.page(tab.id)?.sessionId;
    if (tab.kind === "simulator" || tab.kind === "screen" || tab.kind === "app") return tab.id;
    if (tab.kind === "host") return onTheWay().find((one) => one.id === tab.id)?.sessionId;
    if (tab.kind === "agent") return threads.find(tab.thread)?.session_id;
    return selectedSessionId();
  };
  function findTerminal(terminalId: string) {
    for (const list of Object.values(terminals())) {
      const hit = list.find((t) => t.id === terminalId);
      if (hit !== undefined) return hit;
    }
    return undefined;
  }

  async function openOnHost(sessionId: string, host: string) {
    const tab: TabRef = { kind: "host", id: `${++hostsAsked}` };
    /** False when the owner closed the tab meanwhile. */
    const arrive = (terminal?: Terminal) =>
      batch(() => {
        const tabs = tabsOf(sessionId);
        if (!tabs.some((t) => sameTab(t, tab))) return false;
        const front = frontOf(sessionId);
        if (terminal !== undefined) upsertTerminal(terminal);
        if (sameTab(front, tab))
          tabMemory.setFront(sessionId, terminal === undefined ? nextFront(tabs, tab, front) : { kind: "terminal", id: terminal.id });
        setOnTheWay((all) => all.filter((one) => one.id !== tab.id));
        return true;
      });
    batch(() => {
      setOnTheWay((all) => [...all, { id: tab.id, sessionId, host }]);
      tabMemory.show(sessionId, tab);
    });
    try {
      const terminal = await conn.request("terminal.create", { session_id: sessionId, host });
      if (arrive(terminal)) return;
      dropTerminal(terminal.id);
      conn.request("terminal.close", { terminal_id: terminal.id }).catch(() => {});
    } catch (error) {
      if (arrive()) throw error;
    }
  }

  type Fields = Record<string, unknown>;
  /**
   * The sidebar fields shown ahead of the core, per id: the newest call that changed each one, and
   * the core's last word on it, which a refused call puts back; `heard` once the core itself said
   * it while that call or an earlier one to the field was on its way, so an earlier call's answer
   * never puts its own guess over it.
   */
  type Ahead = { call: number; core: unknown; heard: boolean };
  const shownAhead = {
    projects: new Map<string, Map<string, Ahead>>(),
    sessions: new Map<string, Map<string, Ahead>>(),
  };
  let sidebarCalls = 0;

  /** What the core says of an item, with the fields a call still on its way keeps as shown. */
  function keepAhead<T extends { id: string }>(kind: "projects" | "sessions", shown: T | undefined, item: T): T {
    const fields = shownAhead[kind].get(item.id);
    if (fields === undefined || shown === undefined) return item;
    const kept: Fields = { ...item };
    for (const [field, entry] of fields) {
      entry.core = (item as Fields)[field];
      entry.heard = true;
      kept[field] = (shown as Fields)[field];
    }
    return kept as T;
  }
  /** As `keepAhead` for a list reply; ids an event touched are this window's own copy, not the core's word. */
  function keepAheadAll<T extends { id: string }>(
    kind: "projects" | "sessions",
    shown: T[],
    list: T[],
    touched: (id: string) => boolean,
  ): T[] {
    const byId = new Map(shown.map((item) => [item.id, item]));
    return list.map((item) => (touched(item.id) ? item : keepAhead(kind, byId.get(item.id), item)));
  }

  /**
   * Shows a change to the sidebar at once and sends it. Until it is answered, events keep the
   * fields it changed as shown. Once answered, only those fields change: to what the core said of
   * them meanwhile, or, if it refused, back to what it last said; a field a newer change to it is
   * on its way for stays as shown.
   */
  async function rightAway<T extends { id: string }>(
    kind: "projects" | "sessions",
    store: { list: Accessor<T[]>; set(list: T[]): void },
    next: T[],
    send: () => Promise<unknown>,
  ): Promise<void> {
    const before = new Map(store.list().map((item) => [item.id, item as Fields]));
    const changes = new Map<string, Fields>();
    for (const item of next) {
      const old = before.get(item.id);
      if (old === undefined || old === item) continue;
      const fields: Fields = {};
      for (const field of new Set([...Object.keys(old), ...Object.keys(item)]))
        if ((item as Fields)[field] !== old[field]) fields[field] = (item as Fields)[field];
      if (Object.keys(fields).length > 0) changes.set(item.id, fields);
    }
    if (changes.size === 0) return;
    const call = ++sidebarCalls;
    for (const [id, fields] of changes) {
      const held = shownAhead[kind].get(id) ?? new Map();
      shownAhead[kind].set(id, held);
      for (const field of Object.keys(fields)) {
        const older = held.get(field);
        held.set(field, { call, core: older?.core ?? before.get(id)?.[field], heard: older?.heard ?? false });
      }
    }
    store.set(next);
    let refused = false;
    try {
      await send();
    } catch (error) {
      refused = true;
      throw error;
    } finally {
      const back = new Map<string, Fields>();
      for (const [id, fields] of changes) {
        const held = shownAhead[kind].get(id);
        for (const [field, value] of Object.entries(fields)) {
          const entry = held?.get(field);
          if (entry === undefined) continue;
          if (entry.call === call) {
            held!.delete(field);
            // The core may have placed rows otherwise than this window guessed; its word wins.
            if (refused || entry.heard) back.set(id, { ...back.get(id), [field]: entry.core });
          } else if (!refused && !entry.heard) entry.core = value;
        }
        if (held?.size === 0) shownAhead[kind].delete(id);
      }
      if (back.size > 0)
        store.set(store.list().map((item) => (back.has(item.id) ? { ...item, ...back.get(item.id) } : item)));
    }
  }

  function upsertSession(reported: Session) {
    const shown = sessions.list().find((s) => s.id === reported.id);
    const session = keepAhead("sessions", shown, reported);
    batch(() => {
      // It came back with what was written on the other device.
      if (isArriving(shown) && !isArriving(session)) threads.stale(session.id);
      if (session.archived && selectedSessionId() === session.id) setWanted({ projectId: session.project_id });
      sessions.upsert(session);
    });
  }

  function createSession(projectId: string, worktree: boolean, from?: GithubLink, more: GithubLink[] = []) {
    const params =
      from !== undefined
        ? { project_id: projectId, worktree: true, from, ...(more.length > 0 ? { more_issues: more } : {}) }
        : worktree
          ? { project_id: projectId, worktree }
          : { project_id: projectId };
    return change("sessions", () => conn.request("session.create", params), sessions.upsert);
  }

  const linkKey = (links: (GithubLink | undefined)[]) =>
    links.flatMap((link) => (link === undefined ? [] : [`${isLocal(link) ? "local-" : ""}${link.kind}-${link.number}`])).join(" ");

  const setLeftover = (sessionId: string, on: boolean) =>
    setUnstarted((now) => {
      const next = new Set(now);
      if (on) next.add(sessionId);
      else next.delete(sessionId);
      return next;
    });

  /**
   * Makes a session linked to `links` (the first is its `from`) and its first chat. A session left
   * without its chat is used instead only when it links exactly the same, so no session ends up
   * carrying another start's links. The caller takes the session out of `starting`.
   */
  async function makeWithChat(projectId: string, links: GithubLink[], worktree: boolean, agent: AgentKind) {
    starting.add(projectId);
    let made: Session | undefined;
    try {
      // Until it is gone, a deleted session's branch and folder would give this one a numbered name.
      const going = sessions.list().filter((s) => s.project_id === projectId && s.worktree?.made_by_feresa);
      const answers = going.flatMap((s) => deleting().get(s.id) ?? []);
      if (answers.length > 0 && (worktree || links.length > 0)) await Promise.allSettled(answers);
      const leftovers = sessions
        .list()
        .filter((s) => s.project_id === projectId && leftover(s.id) && !deleting().has(s.id));
      const left = leftovers.find(
        (s) =>
          !s.archived &&
          linkKey([...issuesOf(s), s.pull]) === linkKey(links) &&
          (s.worktree !== undefined) === worktree,
      );
      if (left !== undefined) setLeftover(left.id, false);
      for (const stale of leftovers.filter((s) => s !== left && issuesOf(s).some((i) => links.some((link) => sameItem(link, i))))) {
        await conn.request("session.delete", { session_id: stale.id, delete_branch: true }).catch((error: unknown) => {
          if (left !== undefined) setLeftover(left.id, true);
          throw new Error(`${stale.worktree?.branch ?? stale.title} could not be removed: ${messageOf(error)}`);
        });
        setLeftover(stale.id, false);
        forgetSession(stale.id);
      }
      const [from, ...more] = links;
      const session = left ?? (await createSession(projectId, worktree, from, more));
      made = session;
      starting.add(session.id);
      starting.delete(projectId);
      const thread = await change(
        "threads",
        () => conn.request("thread.create", { session_id: session.id, agent }),
        threads.upsert,
      ).catch((error: unknown) => {
        setLeftover(session.id, true);
        throw error;
      });
      return { session, thread };
    } catch (error) {
      if (made !== undefined) starting.delete(made.id);
      throw error;
    } finally {
      starting.delete(projectId);
    }
  }

  /** As `makeWithChat`, on another device. */
  async function makeAfar(projectId: string, on: StartOn, worktree: boolean, agent: AgentKind, from?: GithubLink) {
    starting.add(projectId);
    try {
      const { session, conn: there } = await afar.make(projectId, on, worktree, from);
      starting.add(session.id);
      try {
        const create = () => there.request("thread.create", { session_id: session.id, agent });
        return { session, thread: await change("threads", create, threads.upsert) };
      } catch (error) {
        starting.delete(session.id);
        throw error;
      }
    } finally {
      starting.delete(projectId);
    }
  }

  // What the start page showed is set on the chat before the message, so the agent never runs on
  // picks the page did not show, whatever the core seeded the new chat with.
  async function sendFirst(threadId: string, start: SessionStart) {
    if (start.model !== undefined) {
      rememberPick({ model: start.model, effort: start.effort });
      await sends.request("thread.set_model", {
        thread_id: threadId,
        model: start.model,
        ...(start.effort === undefined ? {} : { effort: start.effort }),
      });
    }
    if (start.mode !== undefined) {
      rememberPick({ mode: start.mode });
      await sends.request("thread.set_mode", { thread_id: threadId, mode: start.mode });
    }
    await sends.request("thread.send", {
      thread_id: threadId,
      text: start.text,
      images: start.images,
      mentions: start.mentions,
      ...(start.attachments?.length ? { attachments: start.attachments } : {}),
    });
  }

  async function newChat(sessionId: string, agent: AgentKind) {
    if (standInSessions.has(sessionId)) return;
    const thread = await change(
      "threads",
      () => conn.request("thread.create", { session_id: sessionId, agent }),
      threads.upsert,
    );
    tabMemory.show(sessionId, { kind: "chat", id: thread.id });
  }

  async function forkChat(threadId: string, itemId: string, newSession: boolean) {
    const thread = await change(
      "threads",
      () => conn.request("thread.fork", { thread_id: threadId, item_id: itemId, new_session: newSession }),
      threads.upsert,
    );
    batch(() => {
      tabMemory.show(thread.session_id, { kind: "chat", id: thread.id });
      if (newSession) setWanted({ projectId: sessions.list().find((s) => s.id === thread.session_id)?.project_id, sessionId: thread.session_id });
    });
  }

  onCleanup(
    conn.on("project.changed", (project) => {
      journal.projects.touch(project.id);
      projects.upsert(keepAhead("projects", projects.list().find((p) => p.id === project.id), project));
    }),
  );
  onCleanup(conn.on("project.removed", ({ project_id }) => forgetProject(project_id)));
  onCleanup(
    conn.on("session.changed", (session) => {
      journal.sessions.touch(session.id);
      upsertSession(session);
    }),
  );
  onCleanup(conn.on("session.removed", ({ session_id }) => forgetSession(session_id)));
  onCleanup(conn.on("terminal.changed", upsertTerminal));
  onCleanup(conn.on("terminal.removed", ({ terminal_id }) => dropTerminal(terminal_id)));
  onCleanup(
    conn.on("thread.changed", (thread) => {
      journal.threads.touch(thread.id);
      threads.upsert(thread);
    }),
  );

  onCleanup(
    afar.onReread((ids) => {
      for (const id of ids) threads.stale(id);
      const selected = selectedSessionId();
      if (selected !== undefined && ids.includes(selected)) void openSession(selected);
    }),
  );

  createEffect(
    on(conn.state, (state) => {
      if (state !== "open") return;
      setEverOpen(true);
      void reload();
    }),
  );

  const onFocus = () => setOwnFocused(true);
  const onBlur = () => setOwnFocused(false);
  window.addEventListener("focus", onFocus);
  window.addEventListener("blur", onBlur);
  onCleanup(() => {
    window.removeEventListener("focus", onFocus);
    window.removeEventListener("blur", onBlur);
  });

  const reading = new Set<string>();
  function markRead(threadId: string) {
    if (reading.has(threadId)) return;
    reading.add(threadId);
    // A chat left unread costs only its mark, and the next focus or select asks again.
    conn
      .request("thread.mark_read", { thread_id: threadId })
      .catch(() => {})
      .finally(() => reading.delete(threadId));
  }

  const frontTab = () => {
    const id = selectedSessionId();
    return id === undefined ? undefined : frontOf(id);
  };
  const hasPage = (id: string) => {
    const sessionId = tabMemory.page(id)?.sessionId;
    return shownSessions().some((s) => s.id === sessionId && !s.archived);
  };
  const shownTab = createMemo<TabRef | undefined>(
    (before) => {
      if (isArriving(selectedSession())) return undefined;
      const front = frontTab();
      if (front !== undefined) return front.kind === "page" && isCovered() ? undefined : front;
      const id = selectedSessionId();
      // Not asked for yet counts as loading: the selection changes a moment before the list is requested.
      const loading = id === undefined ? undefined : threads.status(id);
      if (loading !== undefined && loading.state !== "loading") return undefined;
      if (before?.kind !== "page") return before;
      return id !== undefined && !isCovered() && hasPage(before.id) ? before : undefined;
    },
    undefined,
    { equals: (a, b) => a === b || sameTab(a, b) },
  );

  /** The chat in front, while the window has focus and nothing covers it. */
  const watched = createMemo(() => {
    const sessionId = selectedSessionId();
    if (!windowFocused() || isCovered() || sessionId === undefined) return undefined;
    const front = frontOf(sessionId);
    return front?.kind === "chat" ? front.id : undefined;
  });

  // An alert for the watched chat marks it unread, and this marks it read again once the owner is
  // there to see it: until then the phone still shows it.
  createEffect(() => {
    const id = watched();
    if (id !== undefined && threads.find(id)?.unread === true && activity.here()) markRead(id);
  });

  // The watched chat is unread only until the owner's next input or until the core hears it was
  // seen, either of which would flash its mark.
  const unreadChat = (id: string) => id !== watched() && threads.find(id)?.unread === true;
  function unreadSession(session: Session) {
    if (!session.unread || watched() === undefined || session.id !== selectedSessionId()) return session.unread;
    return threads.list(session.id).some((thread) => unreadChat(thread.id));
  }

  const openedSessionId = createMemo(() => (isArriving(selectedSession()) ? undefined : selectedSessionId()));
  createEffect(
    on(openedSessionId, (id) => {
      if (id === undefined) return;
      try {
        if (!standInSessions.has(id)) localStorage.setItem(SESSION_KEY, id);
      } catch {
        // A full or blocked storage only forgets the session for the next start.
      }
      void openSession(id);
    }),
  );

  return {
    connection: conn.state,
    everOpen,
    lists,
    projects: projects.list,
    listedProjects,
    elsewhere,
    sessions: shownSessions,
    groups,
    selectedProject,
    selectedSession,
    tabsLoading: () => {
      const id = selectedSessionId();
      return id === undefined ? undefined : threads.status(id);
    },
    tabs: () => {
      const id = selectedSessionId();
      return id === undefined ? [] : tabsOf(id);
    },
    closedTabs: () => {
      const id = selectedSessionId();
      return id === undefined ? [] : closedOf(id);
    },
    frontTab,
    shownTab,
    thread: threads.find,
    terminal: findTerminal,
    unreadChat,
    isReading: (id) => watched() === id && activity.here(),
    unreadSessions: () => new Set(shownSessions().filter(unreadSession).map((s) => s.id)),
    windowFocused,
    covered: isCovered,
    github,
    phone,
    showPhone: (shown = true) =>
      batch(() => {
        if (shown) setGithubWanted();
        setPhone(shown);
      }),
    startFrom,
    setStartFrom: (from) => setStartFrom(from),
    reload,

    showGithub(view = {}) {
      const now = github();
      batch(() => {
        setPhone(false);
        setGithubWanted({
          projectId: view.projectId ?? now?.projectId,
          kind: view.kind ?? kindOf(view) ?? now?.kind,
          open: view.open,
          form: view.form,
        });
      });
    },

    async addProject(path) {
      try {
        const project = await change("projects", () => conn.request("project.add", { path }), projects.upsert);
        batch(() => {
          leavePages();
          setWanted({ projectId: project.id });
        });
      } catch (error) {
        const existing = error instanceof RpcFailure && error.code === "conflict" ? projects.byPath(path) : undefined;
        if (existing === undefined) throw error;
        batch(() => {
          leavePages();
          setWanted({ projectId: existing.id });
        });
      }
    },

    async startSettings(projectId) {
      const [settings, commands] = await Promise.all([
        conn.request("project.start_settings", { project_id: projectId }),
        conn.request("project.commands", { project_id: projectId }),
      ]);
      return { settings, commands };
    },

    async setStartSettings(projectId, skill, files) {
      await conn.request("project.set_start_settings", {
        project_id: projectId,
        ...(skill === undefined ? {} : { skill }),
        files,
      });
    },

    untracked: (projectId, folder) => conn.request("project.untracked", { project_id: projectId, folder }),

    removeProjectCheck(projectId) {
      return conn.request("project.remove_check", { project_id: projectId });
    },

    async removeProject(projectId, agreed) {
      await conn.request("project.remove", { project_id: projectId, agreed });
      forgetProject(projectId);
    },

    startSession(projectId, start) {
      const now = Date.now();
      const sessionId = `starting-${now.toString(36)}-${++standIns}`;
      const threadId = `${sessionId}-chat`;
      const message = { text: start.text, images: start.images, mentions: start.mentions, attachments: start.attachments };
      const title = firstTitle(message);
      const workdir = projects.list().find((p) => p.id === projectId)?.path ?? "";
      // In the project's folder the session is on the folder's branch, which a session there already shows.
      const branch = start.worktree
        ? undefined
        : sessions.list().find((s) => s.workdir === workdir && s.worktree === undefined && s.works_in === undefined)?.branch;
      const session: Session = {
        id: sessionId,
        project_id: projectId,
        title: title ?? "New session",
        workdir,
        ...(branch === undefined ? {} : { branch }),
        pinned: false,
        archived: false,
        status: "running",
        unread: false,
        position: firstPosition(sessions.list()),
        ...(start.on?.send === undefined ? {} : { place: { type: "moving", device: start.on.name } as const }),
        ...(start.from?.kind === "issue" ? { issue: start.from } : start.from?.kind === "pull" ? { pull: start.from } : {}),
        created_ms: now,
        updated_ms: now,
      };
      const thread: Thread = {
        id: threadId,
        session_id: sessionId,
        agent: start.agent,
        title: title ?? "New chat",
        status: "starting",
        unread: false,
        created_ms: now,
        updated_ms: now,
      };
      let handOver!: (threadId: string) => void;
      let fail!: (error: unknown) => void;
      const real = new Promise<string>((resolve, reject) => {
        handOver = resolve;
        fail = reject;
      });
      // What is typed in the stand-in's message box moves to the made chat's once no view of it is left.
      let views = 0;
      let madeChat: string | undefined;
      let noViews: (() => void) | undefined;
      const carry = () => {
        if (views !== 0) return;
        noViews?.();
        if (madeChat !== undefined) moveDraft(chatDraftKey(threadId), chatDraftKey(madeChat));
      };
      const unsent: Returned[] = [];
      const store = createStandInStore(sends, {
        thread,
        message,
        meta: start.meta ?? latestMeta(),
        workdir,
        sentAt: now,
        real,
        onGone: () =>
          queueMicrotask(() => {
            views -= 1;
            carry();
          }),
        onUnsent: (message) => unsent.push(message),
      });
      const standIn: StandIn = {
        sessionId,
        threadId,
        on: start.on?.id,
        open() {
          views += 1;
          return store;
        },
      };
      const known = new Set(sessions.list().map((s) => s.id));
      const before = wanted();
      const drop = () => {
        standInSessions.delete(sessionId);
        standInChats.delete(threadId);
        sessions.drop(sessionId);
        dropSessionTabs(sessionId);
        hold(sessionId);
      };
      batch(() => {
        standInSessions.set(sessionId, standIn);
        standInChats.set(threadId, standIn);
        hold(sessionId, { projectId, known });
        sessions.upsert(session);
        threads.upsert(thread);
        threads.setStatus(sessionId, { state: "ready" });
        tabMemory.show(sessionId, { kind: "chat", id: threadId });
        leavePages();
        setWanted({ projectId, sessionId });
      });

      const made = (async () => {
        let made: { session: Session; thread: Thread };
        try {
          made = await (start.on === undefined
            ? makeWithChat(projectId, start.from === undefined ? [] : [start.from], start.worktree, start.agent)
            : makeAfar(projectId, start.on, start.worktree, start.agent, start.from));
        } catch (error) {
          const shown = wanted().sessionId === sessionId;
          batch(() => {
            drop();
            if (shown) setWanted(before);
          });
          fail(error);
          // Once its view has saved what was typed and every message sent in it has come back.
          await Promise.all([store.settled(), views === 0 ? undefined : new Promise<void>((done) => (noViews = done))]);
          throw new StartFailed(error, shown, [...unsent, takeDraft(chatDraftKey(threadId))]);
        }
        const { session: madeSession, thread: madeThread } = made;
        hold(sessionId, { made: madeSession.id });
        seedFirstMessage(madeThread.id, { images: start.images, sentAt: now });
        const sent = sendFirst(madeThread.id, start);
        // The made chat takes over once it holds the message, so it never shows without it.
        await sent.catch(() => {});
        batch(() => {
          const shown = wanted().sessionId === sessionId;
          handedOver.add(madeSession.id);
          drop();
          // Its project may have been removed while it was being made.
          if (!sessions.list().some((s) => s.id === madeSession.id)) return;
          // Its one chat is already listed, so its tabs are there on the frame it shows.
          if (threads.status(madeSession.id) === undefined) threads.setStatus(madeSession.id, { state: "ready" });
          tabMemory.show(madeSession.id, { kind: "chat", id: madeThread.id });
          if (shown) setWanted({ projectId, sessionId: madeSession.id });
        });
        starting.delete(madeSession.id);
        madeChat = madeThread.id;
        carry();
        handOver(madeThread.id);
        return { sessionId: madeSession.id, threadId: madeThread.id, sent };
      })();
      return { sessionId, threadId, made };
    },

    standIn: (id) => standInSessions.has(id) || standInChats.has(id),
    standInStore: (threadId) => standInChats.get(threadId)?.open(),

    leftover,

    async startIssues(projectId, issues, together, picks, onUnsent) {
      const sorted = [...issues].sort((a, b) => a.number - b.number);
      // One after another, so git never adds two worktrees to the repository at once; the highest
      // number is made last, so it lands at the top of the sidebar as it is at the top of the list.
      const groups = together ? [sorted] : sorted.map((issue) => [issue]);
      const failed: StartFailure[] = [];
      const none: StartSettings = { skill_ready: false, files: [] };
      const settings = await conn.request("project.start_settings", { project_id: projectId }).catch(() => none);
      for (const group of groups) {
        try {
          const { session, thread } = await makeWithChat(projectId, group, true, picks.agent);
          try {
            tabMemory.show(session.id, { kind: "chat", id: thread.id });
            const text = withSkill(startTextFor(group), settings);
            const first = { ...picks, worktree: true, text, images: [], mentions: [] };
            sendFirst(thread.id, first).catch((error: unknown) => onUnsent(thread.id, text, error));
          } finally {
            starting.delete(session.id);
          }
        } catch (error) {
          failed.push(...group.map((link) => ({ link, message: messageOf(error) })));
        }
      }
      return failed;
    },

    // A stand-in has nothing in the core to change yet; the sidebar offers it no menu.
    async renameSession(sessionId, title) {
      if (standInSessions.has(sessionId)) return;
      await change("sessions", () => conn.request("session.update", { session_id: sessionId, title }), upsertSession);
    },

    async pinSession(sessionId, pinned) {
      if (standInSessions.has(sessionId)) return;
      await change("sessions", () => conn.request("session.update", { session_id: sessionId, pinned }), upsertSession);
    },

    reorderSessions(all) {
      const sessionIds = all.filter((id) => sessions.list().some((s) => s.id === id) && !standInSessions.has(id));
      return rightAway("sessions", sessions, reorder(sessions.list(), sessionIds), () =>
        conn.request("session.reorder", { session_ids: sessionIds }),
      );
    },

    reorderProjects(projectIds) {
      return rightAway("projects", projects, reorder(projects.list(), projectIds), () =>
        conn.request("project.reorder", { project_ids: projectIds }),
      );
    },

    async collapseProject(projectId, collapsed) {
      if (isComingProject(projectId)) return;
      const next = projects.list().map((p) => (p.id === projectId && p.collapsed !== collapsed ? { ...p, collapsed } : p));
      return rightAway("projects", projects, next, () =>
        conn.request("project.update", { project_id: projectId, collapsed }),
      );
    },

    async archiveSession(sessionId, archived = true) {
      if (standInSessions.has(sessionId)) return;
      await change(
        "sessions",
        () => conn.request("session.update", { session_id: sessionId, archived }),
        upsertSession,
      );
    },

    async deleteSession(sessionId, options) {
      if (standInSessions.has(sessionId)) return;
      const params: SessionDeleteParams = { session_id: sessionId };
      if (options?.deleteBranch) params.delete_branch = true;
      if (options?.force) params.force = true;
      if (options?.agreed !== undefined) params.agreed = options.agreed;
      const answer = conn.request("session.delete", params);
      batch(() => {
        const session = selectedSession();
        if (session?.id === sessionId) setWanted({ projectId: session.project_id });
        setGoing(sessionId, answer);
      });
      try {
        const { branch_stays, folders_stay } = await answer;
        forgetSession(sessionId);
        return [branch_stays, folders_stay].filter(Boolean).join("\n") || undefined;
      } catch (error) {
        // With the answer lost, only the core's lists tell whether the session went.
        if (error instanceof NotConnected) await new Promise<void>((done) => reloadWaiters.push(done));
        if (sessions.list().some((s) => s.id === sessionId)) throw error;
        return undefined;
      } finally {
        setGoing(sessionId);
      }
    },

    beingDeleted: () => deleting().size,

    deleteCheck(sessionId) {
      return conn.request("session.delete_check", { session_id: sessionId });
    },

    madeSizes(sessionId) {
      return conn.request("session.made_sizes", { session_id: sessionId });
    },

    newChat,
    forkChat,

    async renameChat(threadId, title) {
      if (standInChats.has(threadId)) return;
      await change("threads", () => conn.request("thread.rename", { thread_id: threadId, title }), threads.upsert);
    },

    markRead,

    showChat(sessionId, threadId) {
      const session = sessions.list().find((s) => s.id === sessionId && !s.archived);
      if (session === undefined || deleting().has(sessionId)) return false;
      const listed = threads.status(sessionId)?.state === "ready";
      if (listed && !threads.list(sessionId).some((t) => t.id === threadId)) return false;
      batch(() => {
        leavePages();
        setWanted({ projectId: session.project_id, sessionId });
        tabMemory.show(sessionId, { kind: "chat", id: threadId });
      });
      return true;
    },

    selectSession(sessionId) {
      const session = shownSessions().find((s) => s.id === sessionId);
      batch(() => {
        leavePages();
        setWanted({ projectId: session?.project_id, sessionId });
      });
    },

    selectProject(projectId) {
      batch(() => {
        leavePages();
        setWanted({ projectId });
      });
    },

    async openTerminal(sessionId, host) {
      if (standInSessions.has(sessionId)) return;
      if (host !== undefined) return openOnHost(sessionId, host);
      const terminal = await conn.request("terminal.create", { session_id: sessionId });
      upsertTerminal(terminal);
      tabMemory.show(sessionId, { kind: "terminal", id: terminal.id });
    },

    async runFile(sessionId, path) {
      if (standInSessions.has(sessionId)) return true;
      const terminal = await conn.request("terminal.create", { session_id: sessionId, run: path });
      // A core that does not know `run` opens a plain terminal. One that does names it after the
      // file, which is another name than in `path` where that is a link.
      if (/^Terminal( \d+)?$/.test(terminal.title)) {
        // Left open it is only one tab too many.
        await conn.request("terminal.close", { terminal_id: terminal.id }).catch(() => {});
        return false;
      }
      upsertTerminal(terminal);
      tabMemory.show(sessionId, { kind: "terminal", id: terminal.id });
      return true;
    },

    hostOnTheWay: (id) => onTheWay().find((one) => one.id === id)?.host,

    openDiff(sessionId, path) {
      tabMemory.show(sessionId, { kind: "diff", path });
    },

    openAgent(threadId, itemId, name) {
      const sessionId = threads.find(threadId)?.session_id;
      if (sessionId !== undefined) tabMemory.showAgent(sessionId, { thread: threadId, id: itemId, name });
    },

    agentName({ thread, id }) {
      const agents = tabMemory.entry(threads.find(thread)?.session_id ?? "")?.agents ?? [];
      return agents.find((agent) => agent.thread === thread && agent.id === id)?.name || "Agent";
    },
    openFile(sessionId, path, { note, behind = false } = {}) {
      if (standInSessions.has(sessionId)) return;
      tabMemory.addFile(sessionId, path, note, !behind);
    },

    fileNote: (sessionId, path) => tabMemory.entry(sessionId)?.files.find((file) => file.path === path)?.note,
    dropFileNote: tabMemory.dropNote,

    openSimulator(sessionId, { behind = false } = {}) {
      if (standInSessions.has(sessionId)) return;
      if (behind) tabMemory.addSimulator(sessionId);
      else tabMemory.show(sessionId, { kind: "simulator", id: sessionId });
    },

    hasSimulator: (sessionId) =>
      tabMemory.entry(sessionId)?.simulator === true && shownSessions().some((s) => s.id === sessionId && !s.archived),

    openScreen(sessionId, deviceId, { behind = false } = {}) {
      if (standInSessions.has(sessionId)) return;
      tabMemory.addScreen(sessionId, deviceId);
      if (!behind) tabMemory.show(sessionId, { kind: "screen", id: sessionId });
    },

    screenOf: (sessionId) =>
      shownSessions().some((s) => s.id === sessionId && !s.archived) ? tabMemory.entry(sessionId)?.screen : undefined,

    screensShown: () => tabMemory.screens(shownSessions().filter((s) => !s.archived).map((s) => s.id)),

    openApp(sessionId, app, { behind = false } = {}) {
      if (standInSessions.has(sessionId)) return;
      tabMemory.addApp(sessionId, app);
      if (!behind) tabMemory.show(sessionId, { kind: "app", id: sessionId });
    },

    appOf: (sessionId) =>
      shownSessions().some((s) => s.id === sessionId && !s.archived) ? tabMemory.entry(sessionId)?.app : undefined,

    appsShown: () => shownSessions().filter((s) => !s.archived && tabMemory.entry(s.id)?.app !== undefined).map((s) => s.id),

    openPage(sessionId, address = "", { id = crypto.randomUUID(), behind = false, after } = {}) {
      if (standInSessions.has(sessionId) || isArriving(shownSessions().find((s) => s.id === sessionId))) return id;
      const last = tabsOf(sessionId).at(-1);
      const behindTab = after ?? (last === undefined ? undefined : tabKey(last));
      const page = { id, url: address, title: "", ...(behindTab === undefined ? {} : { after: behindTab }) };
      tabMemory.addPage(sessionId, page, !behind);
      return id;
    },

    page: tabMemory.page,
    pagesOf: (sessionId) => tabMemory.entry(sessionId)?.pages ?? [],
    hasPage,

    setPage(id, { url, title }) {
      const page = tabMemory.page(id);
      if (page === undefined) return;
      const next = { url: url ?? page.url, title: title ?? page.title };
      if (next.url !== page.url || next.title !== page.title) tabMemory.setPage(page.sessionId, id, next);
    },

    setPageSound(id, sound) {
      const page = tabMemory.page(id);
      if (page !== undefined) tabMemory.setPage(page.sessionId, id, { sound });
    },

    selectTab(tab) {
      const sessionId = sessionOfTab(tab);
      if (sessionId !== undefined) tabMemory.setFront(sessionId, tab);
    },

    closeTab(tab, of) {
      const sessionId = of ?? sessionOfTab(tab);
      if (sessionId === undefined || standInSessions.has(sessionId)) return;
      const tabs = tabsOf(sessionId);
      const front = frontOf(sessionId);
      const after =
        tab.kind === "page"
          ? tabMemory.page(tab.id)?.after
          : tab.kind === "agent"
            ? tabKey({ kind: "chat", id: tab.thread })
            : undefined;
      const back = sameTab(tab, front) ? tabs.find((t) => tabKey(t) === after) : undefined;
      const before = tabs[tabs.findIndex((t) => sameTab(t, tab)) - 1];
      const next = back ?? nextFront(tabs, tab, front);
      tabMemory.hide(sessionId, tab, next, before);
      // Closing a chat's tab only stops this window following its events, and closing a terminal
      // that is already gone changes nothing, so a failure leaves nothing for the owner to act on.
      if (tab.kind === "host") setOnTheWay((all) => all.filter((one) => one.id !== tab.id));
      // An agent of the chat left in front still follows them, and stops that itself as it goes.
      const followed = next?.kind === "agent" && tab.kind === "chat" && next.thread === tab.id;
      if (tab.kind === "chat" && !followed) conn.request("thread.close", { thread_id: tab.id }).catch(() => {});
      if (tab.kind === "terminal") {
        dropTerminal(tab.id);
        conn.request("terminal.close", { terminal_id: tab.id }).catch(() => {});
      }
    },

    openTab(threadId) {
      const thread = threads.find(threadId);
      if (thread !== undefined) tabMemory.show(thread.session_id, { kind: "chat", id: threadId });
    },

    retryTabs() {
      const id = selectedSessionId();
      if (id !== undefined) void openSession(id);
    },
  };
}
