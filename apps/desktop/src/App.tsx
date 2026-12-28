import { batch, createEffect, createMemo, createSignal, lazy, Match, on, onCleanup, Show, Switch } from "solid-js";
import "./App.css";
import { createBrowsing } from "./browser/browsing";
import { createClaudePages } from "./browser/claude";
import { AppPreview, ClaudePreview, ScreenPreview, SimulatorPreview } from "./browser/ClaudePreview";
import { editAddress, PagePicture, PageTab } from "./browser/PageTab";
import { createHomecoming } from "./browser/home";
import { createPages, pageKey } from "./browser/pages";
import { BrowserQuestions } from "./browser/Questions";
import type { BrowserShell, PageKey } from "./browser/shell";
import { isSilent } from "./browser/Volume";
import { movedPath, typedText } from "./chat/attachments";
import { ChatView } from "./chat/ChatView";
import { chatDraftKey, joinDrafts, returnDraft } from "./chat/drafts";
import { giveBackUnsent, keepUnsent } from "./chat/unsent";
import { isSite, namedPage, openLink } from "./chat/links";
import { ChatFolderContext, LinksContext, LocalPagesContext, type OpenUrl } from "./chat/linksContext";
import { keepLimits } from "./chat/Meters";
import { latestMeta } from "./chat/metaCache";
import { PresenceContext } from "./chat/news";
import { shownPath } from "./chat/paths";
import type { ThreadStore } from "./chat/threadStore";
import { ConnectionContext, useConnection } from "./client/connection";
import { DiffTab } from "./diff/DiffTab";
import { createFileAsks } from "./files/asks";
import { FileTab } from "./files/FileTab";
import { FileTree } from "./files/FileTree";
import { createFileFinder, fileAt } from "./files/names";
import { createOpenFiles, type OpenFile } from "./files/openFiles";
import { UnsavedDialog } from "./files/UnsavedDialog";
import { DraftsContext, type DraftsEnv } from "./drafts/context";
import { DraftList } from "./drafts/DraftList";
import type { WsConnection } from "./client/ws";
import { ArrivingCard } from "./devices/ArrivingCard";
import { createMovesEnv, MovesContext } from "./devices/context";
import { createHub, type Dial } from "./devices/hub";
import { OnDevice } from "./devices/OnDevice";
import { lookAtBoth, makeOn } from "./devices/startOn";
import { Helping } from "./devices/DeviceStrip";
import { createDeviceTasks, DeviceTasksContext } from "./devices/tasksStore";
import { DevicesPage } from "./devices/DevicesPage";
import { MoveDialog } from "./devices/MoveDialog";
import { filesWhenStopped, onTheWay, whenStopped } from "./devices/words";
import { AddProject } from "./flows/AddProject";
import { ConnectionBanner } from "./flows/ConnectionBanner";
import { ConfirmDialog, DeleteSessionDialog, RemoveProjectDialog, RenameDialog } from "./flows/Dialog";
import { EmptyState, LoadingState } from "./flows/EmptyState";
import { GroupMenu, type MenuGroup } from "./flows/GroupMenu";
import { Menu, type MenuEntry, type Point } from "./flows/Menu";
import { agentNames, createNewChat, createNewTerminal, newTabMenu } from "./flows/NewChat";
import { newSessionProject } from "./flows/NewSession";
import { createNotice, Notice } from "./flows/Notice";
import { GithubPage } from "./github/GithubPage";
import { githubItemOf, isLocal } from "./github/links";
import { createLocalIssues, isKeptHere } from "./github/localIssues";
import { createGithubStore } from "./github/store";
import { createPillPlace } from "./flows/pillPlace";
import { createRestoredNotice } from "./flows/restored";
import { UpdatePill, waitsUntil } from "./flows/UpdatePill";
import { pickedAgent, type Start, StartPage, startDraftKey } from "./flows/StartPage";
import { StartSettingsDialog } from "./flows/StartSettings";
import { type FolderHere, LoadRings } from "./panel/LoadRings";
import { PanelCards } from "./panel/PanelCards";
import { PhonePage } from "./phone/PhonePage";
import { createPhoneStore } from "./phone/store";
import { FilePicker } from "./picker/FilePicker";
import { pick, pickRequest } from "./picker/request";
import { pickUntracked } from "./picker/untracked";
import type { Device } from "./protocol/Device";
import type { GithubLink } from "./protocol/GithubLink";
import type { Move } from "./protocol/Move";
import type { Project } from "./protocol/Project";
import type { RateLimit } from "./protocol/RateLimit";
import type { Session } from "./protocol/Session";
import type { SlashCommand } from "./protocol/SlashCommand";
import type { StartSettings } from "./protocol/StartSettings";
import type { Thread } from "./protocol/Thread";
import type { ThreadStatus } from "./protocol/ThreadStatus";
import { FilesToggle } from "./shell/FilesToggle";
import { Frame } from "./shell/Frame";
import { type AppShell, detectHost, type PickerShell, type UpdateReady, type UpdateShell } from "./shell/host";
import { Island } from "./shell/Island";
import { createPanelMotion, prefersReducedMotion, ToggleSlot } from "./shell/panelMotion";
import { PanelToggle } from "./shell/PanelToggle";
import { createPanelSize, RightPanel } from "./shell/RightPanel";
import { Sidebar } from "./shell/Sidebar";
import { SessionMarks } from "./shell/SessionMarks";
import { type TabStatus, TabStrip } from "./shell/TabStrip";
import { TitleBar } from "./shell/TitleBar";
import { createHosts } from "./ssh/hosts";
import { createClaudeScreens } from "./screen/claude";
import { createScreens } from "./screen/screens";
import { ScreenTab } from "./screen/ScreenTab";
import type { ScreenShell } from "./screen/shell";
import { createApps } from "./apps/apps";
import { AppTab, sendAppPicture } from "./apps/AppTab";
import { createClaudeApps } from "./apps/claude";
import { APPS } from "./apps/kinds";
import type { AppsShell } from "./apps/shell";
import type { SimulatorShell } from "./simulator/shell";
import { createClaudeSimulators } from "./simulator/claude";
import { createSimulators } from "./simulator/simulators";
import { SimulatorTab } from "./simulator/SimulatorTab";
import { createAppState, type DeleteOptions, holdSends, messageOf, StartFailed, type TabRef } from "./state/app";
import { createDevices, underWay } from "./state/devices";
import { createActivity, quiet } from "./state/idle";
import { createNotifier } from "./state/notify";
import { countWorking, isArriving, movesUnderWay } from "./state/sessions";
import { createNothingStopped, createUpdater, takeHandover, type Updater } from "./state/update";
import { parseTabKey, tabKey } from "./state/tabs";
import { Button } from "./ui/Button";
import { Icon, type IconName } from "./ui/Icon";

type Asking =
  | { kind: "delete"; session: Session }
  | { kind: "rename"; session: Session }
  | { kind: "renameChat"; thread: Thread }
  | { kind: "remove"; project: Project }
  | { kind: "startSettings"; project: Project; settings: StartSettings; commands: SlashCommand[] }
  | { kind: "quit"; downloads: string[] }
  | { kind: "move"; session: Session; device?: string }
  /** `from` is where the session is: on its way here, gone, or being handed over to a device that cannot be reached. */
  | { kind: "take"; sessionId: string; device: string; from: "arriving" | "moved" | "handing_over" }
  | { kind: "update"; offered: UpdateReady; running: string }
  | { kind: "updateSimulators"; offered: UpdateReady }
  /** Closing the tab of a file with text that is not saved. */
  | { kind: "unsaved"; file: OpenFile };

const tabStatus: Record<ThreadStatus, TabStatus | undefined> = {
  idle: undefined,
  starting: "running",
  running: "running",
  resuming: "running",
  needs_approval: "needs_you",
  needs_answer: "needs_you",
  failed: "failed",
};

/** A chat whose turn is over while agents it started in the background still work is working. */
function threadTabStatus(thread: Thread): TabStatus | undefined {
  if (thread.status === "idle" && (thread.background_agents ?? 0) > 0) return "running";
  return tabStatus[thread.status];
}

/** A page over the chats: the start page of a project, or the devices. */
type Page = { startIn: string } | "devices";

const PANEL_KEY = "feresa.panel";
const FILES_KEY = "feresa.panel.files";
const PANEL_MIN_W = 1180;
/** How long the word that Feresa updated stays while the window is in front; a window updated behind waits for the owner. */
const UPDATED_FOR_MS = 5_000;
const UPDATED_TICK_MS = 250;
const RESTART_STOPS = "Agents and terminals stop and carry on after the restart.";
const HANDS_OVER = "Agents and terminals keep running.";
const UNKEPT = "What you typed in these files is not saved, and would be lost:";
const ROLLED_BACK = "The update did not work, so Feresa went back to the version before. Nothing was stopped.";
/** How long a failed first send waits to learn which chips the worktree has before giving them back as they were. */
const EXIST_WAIT_MS = 1_000;

/** After the change at hand is on the page. */
const focusMessageBox = () =>
  queueMicrotask(() => document.querySelector<HTMLTextAreaElement>(".app-chat .composer-input")?.focus());

// xterm loads with the first terminal tab, not with the window.
const TerminalView = lazy(() => import("./terminal/TerminalView").then((m) => ({ default: m.TerminalView })));
const HostTab = lazy(() => import("./ssh/HostTab").then((m) => ({ default: m.HostTab })));

export function App(props: {
  /** Connects to a paired device's core; without it the window shows only what is on this device. */
  dial?: Dial;
  pickFolder?(): Promise<string | undefined>;
  /** Reads the disk for the picker. */
  disk?: PickerShell;
  shell?: AppShell;
  updates?: UpdateShell;
  /** False for an interface that no update brought, which then says nothing of one. */
  broughtByUpdate?: boolean;
  browser?: BrowserShell;
  simulators?: SimulatorShell;
  screens?: ScreenShell;
  apps?: AppsShell;
}) {
  const local = useConnection();
  const hub = createHub(local, props.dial);
  const conn = hub.conn;
  // It closes only when the owner leaves it: the selection behind it can change on its own.
  const [page, setPage] = createSignal<Page>();
  // The project whose start page is open; nothing is made in the core until its first message.
  const startIn = createMemo(() => {
    const open = page();
    return typeof open === "object" ? open.startIn : undefined;
  });
  const leavePage = () => setPage();
  const devices = createDevices(conn);
  // A device that is back may have ended a move meanwhile.
  onCleanup(hub.onReread(() => void devices.reload()));
  const activity = createActivity({ fileDrags: detectHost()?.onFileDrag });
  const state = createAppState(conn, () => page() !== undefined, activity, devices, {
    onReread: hub.onReread,
    make: (projectId, on, worktree, from) => makeOn(hub, local, projectId, on, worktree, from),
    elsewhere: hub,
  });
  /** What an update or a quit of Feresa here would touch. */
  const sessionsHere = () => state.sessions().filter((s) => hub.deviceOf(s.id) === undefined);
  const stateHere = { ...state, sessions: sessionsHere };
  const isBrought = props.broughtByUpdate ?? true;
  const handover = takeHandover(isBrought);
  const pages = createPages(props.browser, state, handover);
  const chatConnection = holdSends(conn);
  const openFiles = createOpenFiles(conn, state);
  // What the GitHub page read stays for the window, so it shows at once each time the page opens again.
  const githubStore = createGithubStore(conn);
  const localIssues = createLocalIssues(conn, githubStore);
  /** The store of a project's issues, which also sees to one start of them at a time. */
  const issueStoreOf = (projectId: string) => (keepsIssues(projectId) ? localIssues.store : githubStore);
  const phoneStore = createPhoneStore(conn, activity.here);
  // Only the WebSocket connection keeps its last failure, the core's hello and its endpoint's word; the fake one has none.
  const { lastError, hello, rolledBack } = local as Partial<Pick<WsConnection, "lastError" | "hello" | "rolledBack">>;
  const [rollbackDismissed, setRollbackDismissed] = createSignal(false);
  createEffect(() => {
    if (!rolledBack?.()) setRollbackDismissed(false);
  });
  const notice = createNotice();
  const browsing = props.browser && createBrowsing(props.browser, chatConnection, state, pages, notice);
  const claudePages = props.browser && createClaudePages(props.browser, conn, state, pages, notice.attempt);
  const simulators = props.simulators && createSimulators(props.simulators, state);
  const claudeSimulators = simulators && createClaudeSimulators(conn, state, simulators, notice.attempt);
  const screens = props.screens && createScreens(props.screens, state, devices);
  const claudeScreens = screens && createClaudeScreens(conn, state, screens, notice.attempt);
  const apps = props.apps && createApps(props.apps, state);
  const claudeApps = apps && createClaudeApps(conn, state, apps, notice.attempt);
  const restored = createRestoredNotice(() => hello?.());
  const newChat = createNewChat(state, notice.attempt);
  const newTerminal = createNewTerminal(state, notice.attempt);
  const hosts = createHosts(conn);
  const openHost = (sessionId: string, host: string) =>
    notice.attempt(`Could not open ${host}.`, async () => {
      await state.openTerminal(sessionId, host);
      hosts.opened(host);
    });
  const [nothingStopped, setNothingStopped] = createSignal<() => boolean | undefined>(() => undefined);
  /** The update the window tells about, for as long as it does. */
  const [updated, setUpdated] = createSignal(isBrought ? handover : undefined);
  createEffect(() => {
    const update = updated();
    if (update === undefined) return;
    const nothingStopped = createNothingStopped(local, stateHere, update);
    setNothingStopped(() => nothingStopped);
    let seen = 0;
    const timer = setInterval(() => {
      if (document.hasFocus() && nothingStopped() !== undefined) seen += UPDATED_TICK_MS;
      if (seen >= UPDATED_FOR_MS) setUpdated(undefined);
    }, UPDATED_TICK_MS);
    onCleanup(() => clearInterval(timer));
  });
  const [sidebarHidden, setSidebarHidden] = createSignal(handover?.sidebarHidden ?? false);
  const sidebarMotion = createPanelMotion(() => !sidebarHidden());
  const [panelHidden, setPanelHidden] = createSignal(localStorage.getItem(PANEL_KEY) === "hidden");
  const [filesShown, setFilesShown] = createSignal(localStorage.getItem(FILES_KEY) === "shown");
  const panelSize = createPanelSize();
  const [wide, setWide] = createSignal(window.innerWidth >= PANEL_MIN_W);
  const onResize = () => setWide(window.innerWidth >= PANEL_MIN_W);
  window.addEventListener("resize", onResize);
  onCleanup(() => window.removeEventListener("resize", onResize));
  const [chatStore, setChatStore] = createSignal<ThreadStore>();
  /** Whether something else has the tabs' place. */
  const tabsCovered = () => state.covered() || isArriving(state.selectedSession());
  // The panel shows for any tab of a session once its tabs are up, with the chat's cards while a chat is in front.
  // A session still arriving has no tabs yet, and a web page, the simulator, a screen or another app has the island to itself.
  const panelSession = () =>
    shownKey() === undefined || tabsCovered() || pages.front() !== undefined || otherShown()
      ? undefined
      : state.selectedSession()?.id;
  // Usage windows belong to the account, so the last ones any chat reported stay shown in every chat.
  const [limits, setLimits] = createSignal<RateLimit[]>();
  createEffect(() => {
    const reported = chatStore()?.meta().rate_limits;
    if (reported !== undefined) setLimits((before) => keepLimits(before, reported));
  });
  const holdStore = (store: ThreadStore) => {
    setChatStore(() => store);
    return () => setChatStore((now) => (now === store ? undefined : now));
  };
  // Each panel's button is on the panel while it shows and in the tab row while it is hidden; a
  // press from the tab row hands the keyboard to the button on the panel that comes in.
  let sidebarButton: HTMLButtonElement | undefined;
  let sidebarRowButton: HTMLButtonElement | undefined;
  let panelButton: HTMLButtonElement | undefined;
  let panelRowButton: HTMLButtonElement | undefined;
  function toggleSidebar() {
    const fromRow = document.activeElement === sidebarRowButton;
    setSidebarHidden((hidden) => !hidden);
    if (fromRow && !sidebarHidden()) sidebarButton?.focus();
  }
  function togglePanel() {
    const fromRow = document.activeElement === panelRowButton;
    const hidden = !panelHidden();
    setPanelHidden(hidden);
    try {
      localStorage.setItem(PANEL_KEY, hidden ? "hidden" : "shown");
    } catch {
      // A full or blocked storage only forgets the choice for the next start.
    }
    if (fromRow && !hidden) panelButton?.focus();
  }
  /** Swaps the panel's cards for the files and back; with the panel hidden, brings it in with the files. */
  function toggleFiles() {
    const shown = panelHidden() || !filesShown();
    setFilesShown(shown);
    try {
      localStorage.setItem(FILES_KEY, shown ? "shown" : "hidden");
    } catch {
      // A full or blocked storage only forgets the choice for the next start.
    }
    if (panelHidden()) togglePanel();
  }
  const [menu, setMenu] = createSignal<{ at: Point; label: string } & ({ entries: MenuEntry[] } | { groups: MenuGroup[] })>();
  const [asking, setAsking] = createSignal<Asking>();
  // The device a start that failed was to run on, so its page opens as it was.
  // An object of its own each time, so asking for the same device again opens the page on it again.
  const [startOn, setStartOn] = createSignal<{ device?: string }>();
  const startProject = () => state.projects().find((p) => p.id === startIn());
  const openStart = (projectId?: string) => {
    const target = newSessionProject(state, projectId);
    state.setStartFrom();
    setStartOn();
    if (target === undefined) return;
    batch(() => {
      state.showPhone(false);
      setPage({ startIn: target });
    });
  };
  /** The project's start page, starting from an issue or pull request; nothing is made until the owner sends. */
  const startFromGithub = (projectId: string, from: GithubLink) =>
    batch(() => {
      openStart(projectId);
      state.setStartFrom(from);
    });
  // Remounted only when the project, or the issue or device it starts from, changes, so a list refresh keeps what is typed.
  const startTarget = createMemo(
    () => {
      const project = startProject();
      return project === undefined ? undefined : { project, from: state.startFrom(), on: startOn() };
    },
    undefined,
    {
      equals: (a, b) =>
        a?.project.id === b?.project.id && a?.on === b?.on && a?.from?.kind === b?.from?.kind && a?.from?.number === b?.from?.number && a?.from?.url === b?.from?.url,
    },
  );
  const keepsIssues = (projectId: string) => isKeptHere(state.projects().find((p) => p.id === projectId));
  const repoOf = (projectId: string) => {
    const github = state.projects().find((p) => p.id === projectId)?.github;
    return github === undefined ? undefined : `${github.owner}/${github.repo}`;
  };
  /** Opens an issue or pull request on the GitHub page, in the project whose repository it is in. */
  const openGithubLink = (link: GithubLink, projectId?: string) => {
    const owner =
      projectId ??
      state
        .projects()
        .find((p) => p.github !== undefined && link.url.toLowerCase().includes(`github.com/${repoOf(p.id)?.toLowerCase()}/`))
        ?.id;
    if (owner === undefined) {
      if (!isLocal(link)) openLink(link.url);
      return;
    }
    batch(() => {
      leavePage();
      state.showGithub({ projectId: owner, kind: link.kind, open: { kind: link.kind, number: link.number, ...(isLocal(link) ? { local: true } : {}) } });
    });
  };
  const sessionNamed = (id: string) => state.sessions().find((s) => s.id === id);
  /** The folder on this device a session is about: its own, or its project's here when another device has the session. */
  const folderHere = (sessionId: string | undefined): FolderHere | undefined => {
    const session = sessionNamed(sessionId ?? "");
    if (session === undefined) return undefined;
    if (hub.deviceOf(session.id) === undefined) return { path: session.workdir, of: "session" };
    const project = state.projects().find((p) => p.id === session.project_id);
    return project && hub.onlyOn(project.id) === undefined ? { path: project.path, of: "project" } : undefined;
  };
  /** The other device with the session's own issues, when the project's page here shows this device's. */
  const issuesKeptOn = (session: Session) => {
    const device = hub.deviceOf(session.id);
    return device?.id === hub.onlyOn(session.project_id)?.id ? undefined : device?.name;
  };
  const afarInView = () => hub.deviceOf(state.selectedSession()?.id ?? "");
  /** The addresses the shell gave for the local pages chats name; no other file opens from a link. */
  const localPages = new Set<string>();
  const findFiles = createFileFinder((session_id, paths) => conn.request("files.named", { session_id, paths }));
  /** The address of each path a chat of the session in view names: of a page for an HTML file, else of the file. */
  const findLocalPages = async (workdir: string, paths: string[]) => {
    const session = state.selectedSession();
    // Another device's folder can have the same path as one here, and only files of it open from there.
    const named = afarInView() ? [] : paths.filter((path) => namedPage(path) !== undefined);
    const [pagesFound, files] = await Promise.all([
      named.length === 0 ? undefined : props.browser?.localPages(workdir, named),
      session === undefined || state.standIn(session.id) ? undefined : findFiles(session.id, paths).catch(() => undefined),
    ]);
    for (const address of pagesFound ?? []) if (address !== null) localPages.add(address);
    return paths.map((path, i) => pagesFound?.[named.indexOf(path)] ?? files?.[i] ?? null);
  };
  /** Opens a file of the session in view, for the owner, who may type in it at once. */
  function openFile(path: string, line?: number, heading?: string) {
    const session = state.selectedSession();
    if (session === undefined || tabsCovered() || state.standIn(session.id)) return;
    const file = openFiles.of(session.id, path);
    file.focusNext = file !== shownFile();
    if (line !== undefined) file.goTo({ line });
    else if (heading !== undefined) file.goTo({ heading });
    state.openFile(session.id, path);
  }
  let starting = false;
  /** Runs a file of the session in view as its tab shows it, so what is typed there is saved first. */
  async function runFile(path: string) {
    // The button stays until the terminal is there, and a double click would run the file twice.
    if (starting) return;
    starting = true;
    await notice.attempt(`Could not run ${path.split("/").pop()}.`, async () => {
      const session = state.selectedSession();
      if (session === undefined) return;
      if (openFiles.dirty(session.id, path)) {
        const file = openFiles.of(session.id, path);
        if (!(await file.save())) {
          const theirs = file.theirs();
          const meanwhile = theirs && `It was ${theirs.version === undefined ? "deleted" : "changed"} meanwhile.`;
          throw new Error(`Your edits in it are not saved. ${meanwhile ?? file.problem() ?? ""}`.trim());
        }
      }
      if (!(await state.runFile(session.id, path)))
        throw new Error(`Update Feresa on ${hub.deviceOf(session.id)?.name ?? "this PC"} first.`);
    });
    starting = false;
  }
  createFileAsks(
    conn,
    state,
    openFiles,
    () =>
      tabsCovered() ||
      pages.front() !== undefined ||
      otherShown() ||
      asking() !== undefined ||
      menu() !== undefined ||
      pickRequest() !== undefined,
  );
  /** Tells the chat that asked for something in the file that it is done, once it is saved. */
  async function fileDone(file: OpenFile) {
    const note = state.fileNote(file.sessionId, file.path);
    if (note === undefined || !(await file.save())) return;
    const where = note.line === undefined ? "" : `, line ${note.line}`;
    await notice.attempt("The chat could not be told.", async () => {
      const text = `Done in ${file.path}${where}.`;
      await chatConnection.request("thread.send", { thread_id: note.thread, text, images: [], mentions: [] });
      batch(() => {
        state.dropFileNote(file.sessionId, file.path);
        if (shownFile() === file) state.openTab(note.thread);
      });
    });
  }
  /** Opens a page right after the tab in front; false where no session can take one. */
  function openLinkedPage(address: string): boolean {
    const session = state.selectedSession();
    if (props.browser === undefined || session === undefined || tabsCovered() || state.standIn(session.id)) return false;
    if (afarInView()) return false;
    state.openPage(session.id, address, { after: keyOf(state.frontTab()) });
    pages.focusFront();
    return true;
  }
  /**
   * A link to an issue or pull request of the project in view opens on the GitHub page, any other
   * site as a page of the session. A local page has no program outside to go to, whatever was asked.
   */
  const openUrl: OpenUrl = (href, how) => {
    if (href === null) return;
    if (localPages.has(href)) return void openLinkedPage(href);
    const file = fileAt(href);
    if (file !== undefined) return openFile(file.path, file.line, file.heading);
    if (how?.outside) return openLink(href);
    const item = githubItemOf(href);
    const projectId = state.github()?.projectId ?? state.selectedSession()?.project_id;
    if (item !== undefined && projectId !== undefined && repoOf(projectId)?.toLowerCase() === item.repo) {
      openGithubLink(item.link, projectId);
      return;
    }
    if (!isSite(href) || !openLinkedPage(href)) openLink(href);
  };
  const askDelete = (sessionId: string) => {
    const session = state.sessions().find((s) => s.id === sessionId);
    if (session !== undefined) setAsking({ kind: "delete", session });
  };
  /** Leaves the page in front in the same step, so the session behind it is never in view between the two. */
  const showSession = (sessionId: string) =>
    batch(() => {
      leavePage();
      state.selectSession(sessionId);
    });
  const draftsEnv: DraftsEnv = {
    repoOf,
    keepsIssues,
    onlyOn: hub.onlyOn,
    openIssue: (link, projectId) => openGithubLink(link, projectId),
    sessions: () => state.sessions(),
    leftover: (sessionId) => state.leftover(sessionId),
    startIssues: (projectId, issues, together) =>
      issueStoreOf(projectId).startPicked(projectId, issues, together, (picked, both) => startIssues(projectId, picked, both)),
    startingIn: (projectId) => issueStoreOf(projectId).starting(projectId),
    showSession,
    askDelete,
  };
  createEffect(
    on(startIn, (projectId) => {
      if (projectId === undefined) state.setStartFrom();
    }),
  );
  const showGithub = () =>
    batch(() => {
      leavePage();
      state.showGithub();
    });
  const showPhone = () =>
    batch(() => {
      leavePage();
      state.showPhone();
    });
  const showDevices = () =>
    batch(() => {
      state.showPhone(false);
      setPage("devices");
    });
  const toggleDevices = () => (page() === "devices" ? leavePage() : showDevices());
  const addProject = async (path: string) => {
    await state.addProject(path);
    leavePage();
  };
  createEffect(() => {
    if (startIn() !== undefined && state.lists().state === "ready" && startProject() === undefined) leavePage();
  });
  void giveBackUnsent();
  let reopenStart = handover?.startIn;
  createEffect(() => {
    if (reopenStart === undefined || state.lists().state !== "ready") return;
    const projectId = reopenStart;
    reopenStart = undefined;
    openStart(projectId);
  });

  function start(projectId: string, picked: Start) {
    const from = state.startFrom();
    const { made } = state.startSession(projectId, from === undefined ? picked : { ...picked, from });
    leavePage();
    // Focus was on the page that just went; the new chat's message box takes it, as after any send.
    focusMessageBox();
    const attachments = picked.attachments ?? [];
    const images = picked.shown?.images ?? picked.images.map((image) => ({ ...image, name: "Image" }));
    // Until another device has it, only this window would know the message.
    const arrived =
      picked.on === undefined
        ? () => {}
        : keepUnsent(startDraftKey(projectId, from), { text: typedText(picked.text, attachments), images, files: picked.shown?.files ?? attachments });
    void made.then(({ sent }) => sent).then(arrived, arrived);
    made.then(
      ({ sessionId, threadId, sent }) => {
        // Chips hold full paths in the project folder; a worktree session's chat must point at its own copy,
        // but only where the worktree has one: untracked and ignored files stay where they are.
        const projectPath = state.projects().find((p) => p.id === projectId)?.path;
        const session = sessionNamed(sessionId);
        // The check never holds the handback for long: a box the owner starts typing in takes no returned text.
        const inSession = async <T extends { path: string }>(files: T[]): Promise<T[]> => {
          if (projectPath === undefined || session?.worktree === undefined || conn.state() !== "open") return files;
          const inside = files.map((file) => shownPath(file.path, projectPath));
          const asked = inside.filter((path, i) => path !== files[i]?.path && path !== ".");
          const there =
            asked.length === 0
              ? []
              : await Promise.race([
                  conn.request("files.exist", { session_id: sessionId, paths: asked }).catch(() => undefined),
                  new Promise<undefined>((resolve) => setTimeout(resolve, EXIST_WAIT_MS)),
                ]);
          if (there === undefined) return files;
          return files.map((file, i) => {
            const path = inside[i]!;
            const moved = path === "." || (path !== file.path && there[asked.indexOf(path)] === true);
            return moved ? { ...file, path: movedPath(file.path, projectPath, session.workdir) } : file;
          });
        };
        sent.catch(async (error: unknown) =>
          returnDraft(chatDraftKey(threadId), {
            text: typedText(picked.text, attachments),
            images,
            files: await inSession(picked.shown?.files ?? attachments),
            problem: messageOf(error),
          }),
        );
      },
      // Nothing was made: the message, and whatever followed it in the chat, goes back to the start
      // page it was sent from. The page opens only if the chat was still in front; that page already in
      // front simply takes it.
      (error: unknown) => {
        if (!state.projects().some((p) => p.id === projectId)) return;
        const first = { text: typedText(picked.text, attachments), images, files: picked.shown?.files ?? attachments };
        const failed = error instanceof StartFailed ? error : undefined;
        const back = (failed?.after ?? []).reduce(joinDrafts, first);
        const onItsPage =
          startIn() === projectId && state.startFrom()?.kind === from?.kind && state.startFrom()?.number === from?.number;
        const covered = state.covered();
        batch(() => {
          returnDraft(startDraftKey(projectId, from), { ...back, problem: messageOf(error) });
          if (!onItsPage && (failed?.shown === false || covered)) {
            const name = state.projects().find((p) => p.id === projectId)?.name ?? "the project";
            notice.tell(`The new session in ${name} could not be made: ${messageOf(error)} Its message is back on the start page.`);
            return;
          }
          openStart(projectId);
          state.setStartFrom(from);
          setStartOn({ device: picked.on?.id });
        });
      },
    );
  }

  /** Starts issues on the picks the start page would open with, staying on the page they were picked on. */
  async function startIssues(projectId: string, issues: GithubLink[], together: boolean) {
    const { model, effort, mode } = latestMeta();
    return state.startIssues(
      projectId,
      issues,
      together,
      {
        agent: pickedAgent(),
        ...(model === undefined ? {} : { model }),
        ...(effort === undefined ? {} : { effort }),
        ...(mode === undefined ? {} : { mode }),
      },
      (threadId, text, error) =>
        returnDraft(chatDraftKey(threadId), { text, images: [], files: [], problem: messageOf(error) }),
    );
  }

  // Not a loading state: the lists, the session's tabs and the chat in front have come from the core.
  const contentReady = () => {
    if (state.lists().state === "loading") return false;
    if (page() !== undefined || state.selectedSession() === undefined || isArriving(state.selectedSession())) return true;
    if (state.tabsLoading()?.state !== "ready") return state.tabsLoading()?.state === "failed";
    const front = state.frontTab()?.kind;
    return (front !== "chat" && front !== "agent") || chatStore()?.phase() === "ready" || chatStore()?.phase() === "failed";
  };
  // What leaves another device for this one needs this one only once it arrives.
  const mine = (move: Move) => move.arriving !== undefined || hub.deviceOf(move.session_id) === undefined;
  const going = createMemo(() => movesUnderWay(devices.underWay().filter(mine), sessionsHere()));
  const simulatorsStop = () => (updater?.staysInWindow() ? [] : (simulators?.holding() ?? [])).filter(({ udid }) => !claudeSimulators?.isUsedByCommand(udid)).map(({ title }) => `The simulator “${title}” shuts down.`);
  const appsStop = () => (updater?.staysInWindow() ? [] : (apps?.holding() ?? [])).map(({ title, why }) => (why === "unsaved" ? `The ${title} editor closes, and what is not saved in it is lost.` : `${title} closes.`));
  const unkept = () => openFiles.unkept().map((path) => ({ title: path, why: "unsaved" as const }));
  const updater: Updater | undefined =
    props.updates === undefined
      ? undefined
      : createUpdater(holdSends(local), stateHere, props.updates, {
          keep: () => ({ sidebarHidden: sidebarHidden(), startIn: startIn(), scroll: pages.scroll(), typed: pages.unsent() }),
          contentReady,
          activity,
          attempt: notice.attempt,
          moving: () => going(),
          pages: {
            front: () => pages.front() !== undefined,
            holding: () => [...unkept(), ...pages.holding(), ...(simulators?.holding() ?? []), ...(apps?.holding() ?? [])],
            busy: () => claudePages?.busy() === true || claudeSimulators?.busy() === true || claudeScreens?.busy() === true || claudeApps?.busy() === true,
            async settle(stays) {
              await openFiles.flush();
              return stays ? [] : pages.settle();
            },
            // A simulator or an app would end with the interface that shows it.
            mayStay: () => pages.mayStay() && (simulators?.holding() ?? []).length === 0 && (apps?.windows() ?? []).length === 0,
            comeHome: (may) => pages.comeHome(false, may),
          },
          unread: () => notice.message() !== undefined,
          coreChanged: () => setUpdated({ nothingStopped: true, handedOver: true }),
        });
  const homecoming = createHomecoming(pages, () => state.lists().state === "ready" && claudePages?.busy() !== true && quiet(activity.moment()));
  if (props.updates !== undefined) onCleanup(props.updates.onUpdateAsked(() => void askToUpdate()));

  async function askToUpdate() {
    const ready = updater?.ready();
    if (updater === undefined || ready === undefined) return;
    await openFiles.flush();
    const asks = updater.interrupts() || (ready.with_core && filesStop().length > 0);
    if (!asks && simulatorsStop().length + appsStop().length > 0) return void setAsking({ kind: "updateSimulators", offered: ready });
    if (!asks) return void notice.attempt("Feresa could not update.", () => update(ready));
    const running = ready.seamless ? "" : await updater.running();
    setAsking({ kind: "update", offered: ready, running });
  }

  const pillPlace = createPillPlace();
  /** Whether there is something about an update to say or press; one that will put itself in soon says nothing. */
  const updatePill = () =>
    updater?.ready() !== undefined &&
    (updater.waitsFor() !== undefined || updater.heldByPages() || updater.waitingForQuiet() || !updater.waiting());
  function showPage(id: string) {
    const session = state.page(id)?.sessionId;
    if (session === undefined) return;
    batch(() => {
      showSession(session);
      state.selectTab({ kind: "page", id });
    });
  }

  async function update(offered: UpdateReady) {
    if (!(await updater!.apply(offered))) await askToUpdate();
  }

  const shell = props.shell;
  if (shell !== undefined) {
    const showChat = (sessionId: string, threadId: string) => {
      const shown = state.showChat(sessionId, threadId);
      if (shown) leavePage();
      return shown;
    };
    createNotifier(chatConnection, { ...state, showChat }, shell, Date.now, (id) => hub.deviceOf(id)?.name);
    onCleanup(shell.onQuit(() => void askToQuit(shell)));
  }

  async function quit(shell: AppShell) {
    await openFiles.flush();
    if (conn.state() !== "open") return shell.exit();
    try {
      await conn.request("core.shutdown", {});
    } catch (error) {
      // A core that dropped the connection is stopping or gone; Quit still closes the window.
      if (conn.state() === "open") throw error;
    }
    await shell.exit();
  }

  /** What Quit would stop, a sentence each. */
  const filesStop = () =>
    (devices.devices()?.devices ?? []).filter((it) => onTheWay(it.files)).map((it) => filesWhenStopped(it.name));
  /** The app whose editor is open in one of the sessions. */
  const editorOpenIn = (sessions: string[]) => {
    const one = sessions.flatMap((session) => apps?.editorsIn(session) ?? [])[0];
    return one && APPS[one.app].name;
  };
  const appsUnsaved = () => (apps?.holding() ?? []).filter(({ why }) => why === "unsaved").map(({ title }) => `The ${title} editor is open. Quit closes it, and what is not saved in it is lost.`);
  const quitStops = () => {
    if (conn.state() !== "open") return appsUnsaved();
    const working = countWorking(sessionsHere());
    const agents = `${working === 1 ? "1 agent is" : `${working} agents are`} still working. Quit stops them; they carry on next time Feresa starts.`;
    return [...(working === 0 ? [] : [agents]), ...going().map(whenStopped), ...filesStop(), ...appsUnsaved()];
  };

  async function askToQuit(shell: AppShell) {
    const downloads = props.browser === undefined ? [] : await pages.unfinishedDownloads();
    await openFiles.flush();
    if (quitStops().length > 0 || downloads.length > 0 || unkept().length > 0) setAsking({ kind: "quit", downloads });
    else if (conn.state() !== "open") void shell.exit();
    else void notice.attempt("Feresa could not stop its core.", () => quit(shell));
  }

  const pickFolder = async () => props.pickFolder?.();
  const listsFailed = () => {
    const lists = state.lists();
    return lists.state === "failed" ? lists.message : undefined;
  };
  const tabsFailed = () => {
    const tabs = state.tabsLoading();
    return tabs?.state === "failed" ? tabs.message : undefined;
  };
  const tabLabel = (tab: TabRef) => {
    if (tab.kind === "chat") return state.thread(tab.id)?.title ?? "";
    if (tab.kind === "terminal") return state.terminal(tab.id)?.title ?? "Terminal";
    if (tab.kind === "page") return pages.nameOf(tab.id);
    if (tab.kind === "simulator") return simulators?.of(tab.id)?.name ?? "Simulator";
    if (tab.kind === "screen") return devices.device(state.screenOf(tab.id) ?? "")?.name ?? "Screen";
    if (tab.kind === "app") {
      const one = apps?.inFront(tab.id);
      const app = state.appOf(tab.id);
      return one !== undefined ? APPS[one.app].label(one.title) : app === undefined ? "App" : APPS[app].name;
    }
    if (tab.kind === "host") return state.hostOnTheWay(tab.id) ?? "";
    if (tab.kind === "agent") return state.agentName(tab);
    if (tab.path === "*") return "All changes";
    const parts = tab.path.split(/[\\/]/);
    const sameName = (other: TabRef) =>
      other.kind === "file" && other.path !== tab.path && other.path.split("/").pop() === parts.at(-1);
    // Two files of one name are told apart by their folders.
    return tab.kind === "file" && state.tabs().some(sameName) ? parts.slice(-2).join("/") : parts.at(-1)!;
  };
  const tabIcon = (tab: TabRef): IconName | undefined => {
    if (tab.kind === "simulator") return "phone";
    if (tab.kind === "screen") return "laptop";
    if (tab.kind === "app") return "gamepad";
    if (tab.kind === "file") return "file";
    if (tab.kind === "agent") return "agents";
    const onHost = tab.kind === "host" || (tab.kind === "terminal" && state.terminal(tab.id)?.host !== undefined);
    return onHost ? "server" : undefined;
  };
  // Only chat tabs carry a status and an unread mark, and a file's one that a chat waits on.
  const tabItems = () => {
    const place = state.selectedSession()?.place;
    const device = place?.type === "moved" ? devices.kindOf(place.device_id) : undefined;
    const sessionId = state.selectedSession()?.id ?? "";
    return state.tabs().map((tab) => {
      const waits = tab.kind === "file" && state.fileNote(sessionId, tab.path) !== undefined && tabKey(tab) !== shownKey();
      const thread = tab.kind === "chat" ? state.thread(tab.id) : undefined;
      return {
        id: tabKey(tab),
        label: tabLabel(tab),
        status: thread === undefined ? (waits ? ("needs_you" as const) : undefined) : threadTabStatus(thread),
        unread: thread !== undefined && state.unreadChat(thread.id),
        claude: thread?.agent === "claude" || (tab.kind === "page" && claudePages?.workIn(tab.id)?.over === false) || (tab.kind === "simulator" && claudeSimulators?.atWork(tab.id)?.work.over === false) || (tab.kind === "screen" && claudeScreens?.atWork(tab.id)?.work.over === false) || (tab.kind === "app" && claudeApps?.atWork(tab.id)?.work.over === false),
        ...(thread === undefined ? {} : { device }),
        page: tab.kind === "page" ? { icon: pages.of(tab.id)?.icon, sound: pages.soundOf(tab.id), heard: pages.of(tab.id)?.audible === true || isSilent(pages.soundOf(tab.id)) } : undefined,
        icon: tabIcon(tab),
        cut: tab.kind === "agent",
        ...(tab.kind === "file" ? { title: tab.path, unsaved: openFiles.dirty(sessionId, tab.path) } : {}),
      };
    });
  };
  /** Whether the tab strip's add button has anything to offer. */
  const canAdd = () =>
    (state.selectedSession()?.place === undefined && afarInView()?.away === undefined) || state.closedTabs().length > 0;
  const keyOf = (tab: TabRef | undefined) => (tab === undefined ? undefined : tabKey(tab));
  const shownKey = createMemo(() => keyOf(state.shownTab()));
  /** Whether the tab in view shows something that is not in this window. */
  const otherShown = () => /^(simulator|screen|app):/.test(shownKey() ?? "");
  // As the tab in view, it stays while the next session's tabs load.
  const shownFile = createMemo<OpenFile | undefined>((before) => {
    const key = shownKey();
    const tab = key === undefined ? undefined : parseTabKey(key);
    if (tab?.kind !== "file") return undefined;
    const sessionId = state.selectedSession()?.id;
    return sessionId !== undefined && keyOf(state.frontTab()) === key ? openFiles.of(sessionId, tab.path) : before;
  });
  const shownAgent = createMemo(() => {
    const tab = parseTabKey(shownKey() ?? "");
    return tab?.kind === "agent" ? tab : undefined;
  });
  /** The chat in view, or the one whose agent is. */
  const shownChat = createMemo(() => {
    const tab = parseTabKey(shownKey() ?? "");
    return tab?.kind === "chat" ? tab.id : shownAgent()?.thread;
  });
  const sessionOfThread = (threadId: string) => {
    const sessionId = state.thread(threadId)?.session_id;
    return state.sessions().find((s) => s.id === sessionId);
  };
  // The tabs stay with the tab in view: kept as they were until the session's chat list is in.
  const shownTabs = createMemo<ReturnType<typeof tabItems>>((before) => {
    const tabs = state.tabsLoading();
    return tabs === undefined || tabs.state === "loading" ? before : tabItems();
  }, []);
  const byKey = (act: (tab: TabRef) => void) => (key: string) => {
    const tab = parseTabKey(key);
    if (tab !== undefined) act(tab);
  };
  const chatOfKey = (key: string) => {
    const tab = parseTabKey(key);
    return tab?.kind === "chat" ? state.thread(tab.id) : undefined;
  };

  /** Closes a tab, first asking about text in it that is not saved. */
  function closeTab(tab: TabRef) {
    const session = state.selectedSession();
    if (tab.kind === "app" && apps !== undefined) {
      // What it asks about unsaved work is to be seen.
      if (apps.editorsIn(tab.id).length > 0) state.selectTab(tab);
      return apps.closeTab(tab.id);
    }
    if (tab.kind !== "file" || session === undefined) return state.closeTab(tab);
    if (openFiles.dirty(session.id, tab.path)) {
      setAsking({ kind: "unsaved", file: openFiles.of(session.id, tab.path) });
      return;
    }
    state.closeTab(tab);
    openFiles.forget(session.id, tab.path);
  }

  function deleteSession(session: Session, options?: DeleteOptions) {
    state.deleteSession(session.id, options).then(
      (stays) => {
        openFiles.forgetSession(session.id);
        if (stays !== undefined) notice.tell(stays);
      },
      (error: unknown) => notice.tell(`“${session.title}” could not be deleted. ${messageOf(error)}`),
    );
  }

  function renameChat(key: string) {
    const thread = chatOfKey(key);
    if (thread !== undefined && !state.standIn(thread.id)) setAsking({ kind: "renameChat", thread });
  }

  function tabMenu(key: string, at: Point) {
    const tab = parseTabKey(key);
    const thread = chatOfKey(key);
    if (tab !== undefined && thread === undefined) {
      setMenu({ at, label: tabLabel(tab), entries: [...(tab.kind === "app" ? appEntries(tab.id) : []), { label: "Close", onSelect: () => closeTab(tab) }] });
      return;
    }
    if (thread === undefined || state.standIn(thread.id)) return;
    setMenu({
      at,
      label: thread.title,
      entries: [
        { label: "Rename", onSelect: () => setAsking({ kind: "renameChat", thread }) },
        { label: "Close", onSelect: () => state.closeTab({ kind: "chat", id: thread.id }) },
      ],
    });
  }

  /** What an App tab's window has no buttons for, as nothing of Feresa's is around it. */
  function appEntries(session: string): MenuEntry[] {
    const one = apps?.inFront(session);
    if (apps === undefined || one === undefined) return [];
    const all = apps.ofSession(session);
    const show = (id: string) => {
      apps.choose(session, id);
      selectTab({ kind: "app", id: session });
    };
    return [
      ...(all.length < 2 ? [] : all.map(({ id, app, title }): MenuEntry => ({ label: APPS[app].label(title), checked: id === one.id, onSelect: () => show(id) }))),
      ...(browsing === undefined
        ? []
        : [
            {
              label: "Send picture to chat",
              onSelect: () => {
                show(one.id);
                void notice.attempt("There is no picture of it.", () => sendAppPicture(apps, browsing, one));
              },
            },
          ]),
      { label: `Quit ${APPS[one.app].name}`, onSelect: () => void notice.attempt("It did not close.", () => apps.shell.close(one.id)) },
      { line: true },
    ];
  }

  /** Puts a tab the owner picked in front, a page with the keyboard. */
  function selectTab(tab: TabRef) {
    state.selectTab(tab);
    pages.focusFront();
  }

  function cycleTab(step: number) {
    const tabs = state.tabs();
    if (tabs.length === 0) return;
    const at = tabs.findIndex((t) => tabKey(t) === keyOf(state.frontTab()));
    selectTab(tabs[(at + step + tabs.length) % tabs.length]!);
  }

  function newPage(after?: string) {
    const session = state.selectedSession();
    if (session !== undefined && !afarInView()) state.openPage(session.id, undefined, { after });
  }

  // A session or chat still being made has nothing to add to, rename or close yet.
  function addTab(button: HTMLElement) {
    if (state.standIn(state.selectedSession()?.id ?? "")) return;
    const box = button.getBoundingClientRect();
    setMenu({
      at: { x: box.left, y: box.bottom + 4 },
      label: "New tab",
      ...newTabMenu(state, {
        newChat: () => void newChat(),
        newTerminal: () => void newTerminal(),
        newPage: props.browser && !afarInView() ? () => newPage() : undefined,
        openGodot: apps && !afarInView() ? () => state.openApp(state.selectedSession()!.id, "godot") : undefined,
        openSimulator: simulators && !afarInView() ? () => state.openSimulator(state.selectedSession()!.id) : undefined,
        screens: screens && !afarInView() ? screens.offered() : [],
        openScreen: (device) => state.openScreen(state.selectedSession()!.id, device),
        hosts: afarInView() ? [] : hosts.names(),
        openHost: (host) => void openHost(state.selectedSession()!.id, host),
        reached: afarInView()?.away === undefined,
      }),
    });
  }

  function moveEntries(session: Session): MenuEntry[] {
    const move = devices.moveOf(session.id);
    if (move?.phase.type === "waiting")
      return [
        {
          label: "Cancel the move",
          onSelect: () => void notice.attempt("Could not cancel the move.", () => devices.cancel(session.id)),
        },
        { line: true },
      ];
    const moving = move !== undefined && underWay(move);
    if (session.place !== undefined || moving || !devices.devices()?.devices.length) return [];
    const me = devices.devices()?.id;
    if (hub.deviceOf(session.id) !== undefined)
      return me === undefined
        ? []
        : [{ label: "Move here…", onSelect: () => setAsking({ kind: "move", session, device: me }) }, { line: true }];
    return [{ label: "Move to…", onSelect: () => setAsking({ kind: "move", session }) }, { line: true }];
  }

  /** Where a session can go: from another device, only here. */
  function devicesToMoveTo(sessionId: string): Device[] {
    const all = devices.devices();
    if (all === undefined) return [];
    if (hub.deviceOf(sessionId) === undefined) return all.devices;
    return all.id === undefined ? [] : [{ id: all.id, name: all.name, kind: all.kind, online: true }];
  }

  /** Moves again; what needs an answer first opens the dialog on the same device. Rejects with why it cannot move. */
  async function tryMoveAgain(move: Move) {
    const { session_id, device_id } = move;
    /** Claude can have started it again meanwhile. */
    const started = () => {
      const now = devices.moveOf(session_id);
      return now !== undefined && underWay(now);
    };
    const check = await devices.check(session_id, device_id);
    const session = sessionNamed(session_id);
    if (started() || session === undefined) return;
    if (check.problem !== undefined) throw new Error(check.problem);
    if (check.running.length > 0 || check.missing_project !== undefined)
      return void setAsking({ kind: "move", session, device: device_id });
    await devices.move({ session_id, device_id }).catch((error: unknown) => {
      if (!started()) throw error;
    });
  }

  const deviceTasks = createDeviceTasks(chatConnection, (id) => state.sessions().find((s) => s.id === id)?.title);
  const movesEnv = createMovesEnv(state, devices, hub, {
    useHere(sessionId) {
      const place = sessionNamed(sessionId)?.place;
      if (place?.type !== "moved" && place?.type !== "moving") return;
      const from = place.type === "moved" ? "moved" : "handing_over";
      setAsking({ kind: "take", sessionId, device: place.device, from });
    },
    tryAgain: tryMoveAgain,
  });
  const arriving = () => {
    const session = state.selectedSession();
    return session?.place?.type === "arriving" ? { sessionId: session.id, ...session.place } : undefined;
  };

  function sessionMenu(sessionId: string, at: Point) {
    const session = state.sessions().find((s) => s.id === sessionId);
    if (session === undefined || state.standIn(sessionId) || isArriving(session)) return;
    if (hub.deviceOf(sessionId)?.away !== undefined) return;
    setMenu({
      at,
      label: session.title,
      entries: [
        ...moveEntries(session),
        { label: "Rename", onSelect: () => setAsking({ kind: "rename", session }) },
        {
          label: session.pinned ? "Unpin" : "Pin",
          onSelect: () =>
            void notice.attempt(`Could not ${session.pinned ? "unpin" : "pin"} the session.`, () =>
              state.pinSession(session.id, !session.pinned),
            ),
        },
        { label: "Delete session", onSelect: () => setAsking({ kind: "delete", session }) },
      ],
    });
  }

  const [settingsSaved, setSettingsSaved] = createSignal(0);

  async function openStartSettings(project: Project) {
    await notice.attempt("Could not open the start settings.", async () => {
      setAsking({ kind: "startSettings", project, ...(await state.startSettings(project.id)) });
    });
  }

  function projectMenu(projectId: string, at: Point) {
    const project = state.projects().find((p) => p.id === projectId);
    if (project === undefined) return;
    setMenu({
      at,
      label: project.name,
      entries: [
        { label: `New session in ${project.name}`, onSelect: () => openStart(project.id) },
        ...(project.is_git ? [{ label: "Start settings", onSelect: () => void openStartSettings(project) }] : []),
        { label: "Remove project", onSelect: () => setAsking({ kind: "remove", project }) },
      ],
    });
  }

  const othersAfar = () => (devices.devices()?.devices ?? []).flatMap((it) => hub.device(it.id) ?? []);

  function deviceMenu(deviceId: string, at: Point) {
    const there = state.projects().filter((p) => hub.projectOn(deviceId, p.id) !== undefined);
    setMenu({
      at,
      label: `New session on ${hub.device(deviceId)?.name}`,
      entries: there.map((project) => ({
        label: `New session in ${project.name}`,
        onSelect: () =>
          batch(() => {
            openStart(project.id);
            setStartOn({ device: deviceId });
          }),
      })),
    });
  }

  const panelWanted = () => (!panelHidden() && wide() ? panelSession() : undefined);
  // The panel belongs to a session's tabs, so going to or from a page without it (the start page, the
  // GitHub page, or the first tabs coming up at start) is another page: the panel is simply there or not.
  // It eases only when the owner shows or hides it, or the window's width does, on a page that has it.
  const panelTarget = createMemo<{ page: boolean; shown: boolean; snap: boolean }>((before) => {
    const page = panelSession() !== undefined;
    return { page, shown: panelWanted() !== undefined, snap: before !== undefined && before.page !== page };
  });
  const panelMotion = createPanelMotion(
    () => panelTarget().shown,
    () => panelTarget().snap || prefersReducedMotion(),
  );
  // While it closes, the panel keeps the session it showed, so its cards fade out with it.
  const panelShown = createMemo<string | undefined>((last) =>
    panelMotion.mounted() ? (panelWanted() ?? last) : undefined,
  );
  // Only while the owner has hidden it: a panel hidden by a narrow window or a page in front has no button.
  const panelRowShown = () => panelHidden() && wide() && panelSession() !== undefined;

  const pageShown = () => state.github() !== undefined || state.phone();

  // `code` names the key's place, so the shortcuts stay put on any keyboard layout.
  function shortcut(key: Omit<PageKey, "page">): boolean {
    if (asking() !== undefined || pickRequest() !== undefined || browsing?.question() !== undefined) return false;
    const page = pages.front();
    const asked = page === undefined ? undefined : pageKey(key);
    if (page !== undefined && asked !== undefined) {
      if (asked === "address") editAddress(pages);
      else if (asked === "find") browsing?.find.open();
      else if (asked === "full") {
        browsing?.dismiss();
        pages.toggleFull();
      }
      else if (asked === "tools") {
        // Tools that were open lie under the page.
        const areCovered = pages.isFull() && browsing?.tools.of(page).open();
        pages.leaveFull();
        if (!areCovered) browsing?.tools.toggle(page);
      }
      else void notice.attempt("That did not reach the page.", () => pages.act(page, asked));
      return true;
    }
    if (!key.ctrl || key.alt) return false;
    // The tabs are behind a page, so what acts on them waits until it closes.
    if (tabsCovered() && ["Tab", "KeyT", "KeyW", "Backquote"].includes(key.code)) return false;
    const front = state.frontTab();
    if (key.code === "KeyB") pages.leaveFull();
    if (key.code === "Tab") cycleTab(key.shift ? -1 : 1);
    else if (key.shift && key.code === "KeyB") togglePanel();
    else if (key.shift) return false;
    else if (key.code === "KeyB") toggleSidebar();
    else if (key.code === "KeyT") {
      if (front?.kind === "page") newPage(tabKey(front));
      else void newChat("claude");
    } else if (key.code === "KeyW") {
      if (front !== undefined) closeTab(front);
      pages.focusFront();
    } else if (key.code === "KeyN") openStart();
    else if (key.code === "Backquote") void newTerminal();
    else return false;
    // The keyboard was in the page or its address row, and both are gone.
    if (page !== undefined && pages.front() === undefined) focusMessageBox();
    return true;
  }
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.metaKey) return;
    const key = { code: event.code, ctrl: event.ctrlKey, shift: event.shiftKey, alt: event.altKey };
    // Held down, F5 meant for the page would reload Feresa's own.
    const handled = event.repeat ? pages.front() !== undefined && pageKey(key) !== undefined : shortcut(key);
    if (handled) event.preventDefault();
  };
  window.addEventListener("keydown", onKeyDown);
  onCleanup(() => window.removeEventListener("keydown", onKeyDown));
  if (props.browser !== undefined) onCleanup(props.browser.onKey(shortcut));

  return (
    <ConnectionContext.Provider value={chatConnection}>
      <Frame
        motion={sidebarMotion}
        sidebarToggle={() => sidebarRowButton}
        sidebar={
          <Sidebar
            projects={state.listedProjects()}
            sessions={state.sessions()}
            selected={
              page() !== "devices" && (!pageShown() || startProject() !== undefined)
                ? state.selectedSession()?.id
                : undefined
            }
            unread={state.unreadSessions()}
            toggle={<PanelToggle panel="sidebar" hidden={sidebarHidden()} onToggle={toggleSidebar} ref={sidebarButton} />}
            github={{ selected: state.github() !== undefined && page() === undefined, onOpen: showGithub }}
            devices={{ selected: page() === "devices" || state.phone(), onOpen: toggleDevices }}
            deviceKind={devices.kindOf}
            deviceOf={hub.deviceOf}
            afar={{
              list: othersAfar(),
              elsewhere: state.elsewhere,
              isFolded: hub.isFolded,
              onFold: hub.fold,
              onNewSession: deviceMenu,
            }}
            onSelect={showSession}
            onNewSession={openStart}
            onSessionMenu={sessionMenu}
            onRemoveSession={askDelete}
            onProjectMenu={projectMenu}
            onReorderSessions={(ids) =>
              void notice.attempt("Could not move the session.", () => state.reorderSessions(ids))
            }
            onReorderProjects={(ids) =>
              void notice.attempt("Could not move the project.", () => state.reorderProjects(ids))
            }
            onCollapse={(projectId, collapsed) =>
              void notice.attempt(`Could not ${collapsed ? "fold" : "unfold"} the project.`, () =>
                state.collapseProject(projectId, collapsed),
              )
            }
            action={<AddProject icon label="Add project folder" pickFolder={pickFolder} addProject={addProject} />}
          />
        }
      >
        <LinksContext.Provider value={openUrl}>
        <LocalPagesContext.Provider value={findLocalPages}>
        <DraftsContext.Provider value={draftsEnv}>
        <MovesContext.Provider value={movesEnv}>
        <DeviceTasksContext.Provider value={deviceTasks}>
        <PresenceContext.Provider value={state.isReading}>
        <Island>
          <div class="app-top" data-drag-region>
            <ToggleSlot side="start" open={sidebarHidden()} moving={sidebarMotion.moving()}>
              <PanelToggle panel="sidebar" hidden={sidebarHidden()} onToggle={toggleSidebar} ref={sidebarRowButton} />
            </ToggleSlot>
            <Show when={state.selectedSession() && !tabsCovered()}>
              <TabStrip
                tabs={shownTabs()}
                selected={shownKey()}
                onSelect={byKey(selectTab)}
                onClose={byKey(closeTab)}
                onSound={(key, sound) =>
                  byKey((tab) => {
                    if (tab.kind !== "page") return;
                    void notice.attempt("The sound of the page did not change.", () => pages.setSound(tab.id, sound));
                  })(key)
                }
                onRename={renameChat}
                onMenu={tabMenu}
                onAdd={canAdd() ? addTab : undefined}
              />
            </Show>
            <TitleBar>
              <Show when={tabsCovered() ? undefined : state.selectedSession()?.id} keyed>
                {(sessionId) => (
                  <Show when={sessionNamed(sessionId)}>
                    {(session) => (
                      <OnDevice hub={hub} sessionId={sessionId}>
                      <SessionMarks
                        session={session()}
                        making={state.standIn(sessionId)}
                        keptOn={issuesKeptOn(session())}
                        onOpen={(link) => openGithubLink(link, session().project_id)}
                        onReview={() => state.openDiff(sessionId, "*")}
                        onMenu={(at, entries) => setMenu({ at, label: "Issues", entries })}
                      />
                      </OnDevice>
                    )}
                  </Show>
                )}
              </Show>
              <ToggleSlot side="end" open={panelRowShown()} moving={panelMotion.moving()}>
                <FilesToggle shown={false} onToggle={toggleFiles} />
                <PanelToggle panel="right" hidden={panelHidden()} onToggle={togglePanel} ref={panelRowButton} />
                <span class="titlebar-sep" aria-hidden="true" />
              </ToggleSlot>
            </TitleBar>
          </div>
          <div class="app-body">
            <main class="app-chat">
              <div class="app-notices">
                <ConnectionBanner state={state.connection()} everOpen={state.everOpen()} reason={lastError?.()} />
                <Notice message={restored.message()} onDismiss={restored.dismiss} />
                <Notice message={notice.message()} onDismiss={notice.dismiss} />
                <Notice
                  message={rolledBack?.() && !rollbackDismissed() ? ROLLED_BACK : undefined}
                  onDismiss={() => setRollbackDismissed(true)}
                />
                <Show when={updated() !== undefined && !rolledBack?.() && nothingStopped()() !== undefined}>
                  <div class="banner" role="status">
                    {nothingStopped()() ? "Updated, nothing was stopped" : "Feresa updated."}
                  </div>
                </Show>
              </div>
              <Show when={updatePill()}>
                <UpdatePill at={pillPlace}>
                  <Switch>
                    <Match when={updater!.waitsFor()}>
                      {(holding) => (
                        <>
                          <span>{waitsUntil(holding())}</span>
                          <Show when={holding().page}>
                            {(page) => <Button onClick={() => showPage(page())}>Show page</Button>}
                          </Show>
                        </>
                      )}
                    </Match>
                    <Match when={updater!.waitingForQuiet() && !updater!.heldByPages()}>
                      <span>Update waits until nothing is running</span>
                      <Button kind="primary" onClick={() => void askToUpdate()}>Update now</Button>
                    </Match>
                    <Match when={true}>
                      <Button kind="primary" onClick={() => void askToUpdate()}>Update</Button>
                    </Match>
                  </Switch>
                </UpdatePill>
              </Show>
              <div class="app-float" />
              <Switch>
                {/* Before the lists: it needs none of them. */}
                <Match when={state.phone()}>
                  <PhonePage store={phoneStore} onBack={showDevices} />
                </Match>
                <Match when={state.lists().state === "loading"}>
                  <LoadingState />
                </Match>
                <Match when={listsFailed()}>
                  {(message) => (
                    <EmptyState title="Feresa could not load your projects" text={message()}>
                      <Button onClick={() => void state.reload()}>Try again</Button>
                    </EmptyState>
                  )}
                </Match>
                <Match when={page() === "devices"}>
                  <Show
                    when={devices.devices()}
                    fallback={
                      <Show when={devices.problem()} fallback={<LoadingState />}>
                        {(message) => (
                          <EmptyState title="The devices could not be loaded" text={message()}>
                            <Button onClick={() => void devices.reload()}>Try again</Button>
                          </EmptyState>
                        )}
                      </Show>
                    }
                  >
                    {(list) => (
                      <DevicesPage
                        state={devices}
                        devices={list()}
                        projects={state.projects().filter((it) => hub.onlyOn(it.id) === undefined)}
                        phone={phoneStore}
                        canPick={props.disk !== undefined}
                        onPhone={showPhone}
                        onLeave={leavePage}
                      />
                    )}
                  </Show>
                </Match>
                <Match when={startTarget()} keyed>
                  {({ project, from, on }) => (
                    <StartPage
                      project={project}
                      from={from}
                      settingsSaved={settingsSaved()}
                      devices={{
                        kind: devices.devices()?.kind ?? "desktop",
                        others: othersAfar(),
                        only: hub.onlyOn(project.id)?.id,
                        first: on?.device,
                        look: (deviceId) => lookAtBoth(hub, local, project, deviceId),
                      }}
                      onStart={(picked) => start(project.id, picked)}
                      onLeave={() => leavePage()}
                    />
                  )}
                </Match>
                <Match when={state.github()}>
                  {(view) => (
                    <GithubPage
                      projects={state.projects()}
                      sessions={state.sessions()}
                      view={view()}
                      onView={state.showGithub}
                      store={githubStore}
                      local={localIssues}
                      onlyOn={hub.onlyOn}
                      onStart={startFromGithub}
                      onStartIssues={startIssues}
                      leftover={state.leftover}
                      drafts={(projectId) => (
                        <ConnectionContext.Provider value={hub.connectionTo(hub.onlyOn(projectId)?.id ?? "") ?? conn}>
                          <DraftList projectId={projectId} onOpenIssue={(link) => openGithubLink(link, projectId)} />
                        </ConnectionContext.Provider>
                      )}
                      onGoToSession={showSession}
                    />
                  )}
                </Match>
                <Match when={state.projects().length === 0 && state.selectedSession() === undefined}>
                  <EmptyState
                    title="Add a project to start"
                    text="A project is a folder on this PC. Sessions and their chats with agents work inside it."
                  >
                    <AddProject pickFolder={pickFolder} addProject={addProject} />
                  </EmptyState>
                </Match>
                <Match when={arriving()}>
                  {(place) => (
                    <Show when={place().sessionId} keyed>
                      {(sessionId) => (
                        <ArrivingCard
                          device={place().device}
                          kind={devices.kindOf(place().device_id)}
                          move={devices.arrivals().find((m) => m.session_id === sessionId)}
                          from={devices.reachOf(place().device_id)}
                          onTake={() => setAsking({ kind: "take", sessionId, device: place().device, from: "arriving" })}
                        />
                      )}
                    </Show>
                  )}
                </Match>
                <Match when={state.selectedSession()}>
                  <Switch>
                    {/* Not keyed: one chat to the next is a swap inside the view, not a new view. */}
                    <Match when={shownChat()}>
                      {(threadId) => (
                        <ChatView
                          threadId={threadId()}
                          agent={shownAgent()?.id}
                          status={state.thread(threadId())?.status}
                          limits={limits()}
                          onStore={holdStore}
                          onFork={state.forkChat}
                          onOpenAgent={state.openAgent}
                          storeOf={state.standInStore}
                          workdir={sessionOfThread(threadId())?.workdir}
                          branch={sessionOfThread(threadId())?.branch}
                          project={state.projects().find((p) => p.id === sessionOfThread(threadId())?.project_id)?.name}
                        />
                      )}
                    </Match>
                    <Match when={browsing && pages.front()} keyed>
                      {(id) => (
                        <PageTab
                          id={id}
                          pages={pages}
                          browsing={browsing!}
                          claude={claudePages!}
                          homecoming={homecoming}
                          moving={sidebarMotion.moving() || panelMotion.moving()}
                          attempt={notice.attempt}
                        />
                      )}
                    </Match>
                    <Match when={shownFile()} keyed>
                      {(file) => (
                        <ChatFolderContext.Provider value={() => sessionNamed(file.sessionId)?.workdir}>
                          <FileTab file={file} note={state.fileNote(file.sessionId, file.path)} onDone={() => fileDone(file)} onRun={() => void runFile(file.path)} />
                        </ChatFolderContext.Provider>
                      )}
                    </Match>
                    <Match when={shownKey()} keyed>
                      {(key) => {
                        const tab = parseTabKey(key)!;
                        if (tab.kind === "host") return <EmptyState title={`Connecting to ${state.hostOnTheWay(tab.id) ?? "the host"}…`} />;
                        const session = state.selectedSession();
                        if (tab.kind === "terminal") {
                          const host = afarInView() ? undefined : state.terminal(tab.id)?.host;
                          return host === undefined ? (
                            <OnDevice hub={hub} sessionId={session?.id}>
                              <TerminalView terminalId={tab.id} />
                            </OnDevice>
                          ) : (
                            <HostTab terminalId={tab.id} host={host} running={state.terminal(tab.id)?.status === "running"} hosts={hosts} attempt={notice.attempt} />
                          );
                        }
                        if (tab.kind === "simulator")
                          return simulators && browsing ? (
                            <SimulatorTab
                              sessionId={tab.id}
                              project={state.projects().find((p) => p.id === session?.project_id)?.name}
                              simulators={simulators}
                              browsing={browsing}
                              claude={claudeSimulators}
                              attempt={notice.attempt}
                            />
                          ) : undefined;
                        if (tab.kind === "screen")
                          return screens && browsing ? (
                            <Show when={state.screenOf(tab.id)} keyed>
                              {(device) => (
                                <ScreenTab
                                  sessionId={tab.id}
                                  deviceId={device}
                                  screens={screens}
                                  browsing={browsing}
                                  claude={claudeScreens}
                                  attempt={notice.attempt}
                                  onClose={() => state.closeTab(tab)}
                                />
                              )}
                            </Show>
                          ) : undefined;
                        if (tab.kind === "app")
                          return apps && browsing ? (
                            <Show when={state.appOf(tab.id)} keyed>
                              {(app) => (
                                <AppTab
                                  sessionId={tab.id}
                                  app={app}
                                  folder={session?.works_in ?? session?.workdir}
                                  apps={apps}
                                  browsing={browsing}
                                  claude={claudeApps}
                                  moving={sidebarMotion.moving() || panelMotion.moving()}
                                  pickFile={async () => (await pick("files", { title: `Where is ${APPS[app].name}?`, action: "Use this" }))[0]}
                                  attempt={notice.attempt}
                                />
                              )}
                            </Show>
                          ) : undefined;
                        return session === undefined || tab.kind !== "diff" ? undefined : (
                          <OnDevice hub={hub} sessionId={session.id}>
                            <DiffTab
                              sessionId={session.id}
                              path={tab.path}
                              workdir={session.works_in ?? session.workdir}
                              onOpen={openFile}
                            />
                          </OnDevice>
                        );
                      }}
                    </Match>
                    <Match when={tabsFailed()}>
                      {(message) => (
                        <EmptyState title="The chats could not be loaded" text={message()}>
                          <Button onClick={state.retryTabs}>Try again</Button>
                        </EmptyState>
                      )}
                    </Match>
                    <Match when={state.tabsLoading()?.state !== "ready"}>
                      <LoadingState />
                    </Match>
                    <Match when={true}>
                      <EmptyState title="No chat open" text="Closed chats are under the + beside the tabs.">
                        <Show when={state.selectedSession()?.place === undefined}>
                          <Button kind="primary" onClick={() => void newChat("claude")}>
                            <Icon name="plus" />
                            New {agentNames.claude} chat
                          </Button>
                        </Show>
                      </EmptyState>
                    </Match>
                  </Switch>
                </Match>
                <Match when={state.selectedProject()}>
                  {(project) => (
                    <EmptyState
                      title={`No sessions in ${project().name} yet`}
                      text="A session is one piece of work in this folder, with its own chats."
                    >
                      <Button kind="primary" onClick={() => openStart(project().id)}>
                        <Icon name="plus" />
                        New session
                      </Button>
                    </EmptyState>
                  )}
                </Match>
              </Switch>
            </main>
            <Show when={panelMotion.mounted()}>
              {/* Keyed on the session, so switching chats or tabs inside it keeps the panel as it is. */}
              <RightPanel
                size={panelSize}
                motion={panelMotion}
                session={panelShown()}
                head={
                  <>
                    <FilesToggle shown={filesShown()} onToggle={toggleFiles} />
                    <PanelToggle panel="right" hidden={panelHidden()} onToggle={togglePanel} ref={panelButton} />
                  </>
                }
                toggle={() => (panelRowShown() ? panelRowButton : undefined)}
                foot={
                  <>
                    <Helping />
                    <LoadRings folder={folderHere(panelShown())} />
                  </>
                }
              >
                {(sessionId) => (
                  <Show
                    when={!filesShown()}
                    fallback={
                      <FileTree
                        sessionId={sessionId}
                        folder={sessionNamed(sessionId)?.works_in ?? sessionNamed(sessionId)?.workdir}
                        working={sessionNamed(sessionId)?.status === "running"}
                        saves={openFiles.saves()}
                        shown={shownFile()?.path}
                        onOpen={openFile}
                        onRun={(path) => void runFile(path)}
                      />
                    }
                  >
                    <Show when={claudePages}>
                      {(claude) => (
                        <ClaudePreview claude={claude()} pages={pages} onOpen={(id) => state.selectTab({ kind: "page", id })} />
                      )}
                    </Show>
                    <Show when={claudeSimulators}>
                      {(claude) => (
                        <SimulatorPreview claude={claude()} onOpen={(id) => state.selectTab({ kind: "simulator", id })} />
                      )}
                    </Show>
                    <Show when={claudeScreens}>
                      {(claude) => <ScreenPreview claude={claude()} onOpen={(id) => state.selectTab({ kind: "screen", id })} />}
                    </Show>
                    <Show when={claudeApps}>
                      {(claude) => <AppPreview claude={claude()} onOpen={(id) => state.selectTab({ kind: "app", id })} />}
                    </Show>
                    <Show when={chatStore()} keyed>
                      {(store) => (
                        <OnDevice hub={hub} sessionId={panelShown()}>
                          <PanelCards
                            store={store}
                            shownAgent={shownAgent()?.id}
                            onOpenAgent={(id, name) => {
                              // The card shows from what was remembered, a moment before the chat is loaded.
                              const thread = store.thread()?.id ?? shownChat();
                              if (thread !== undefined) state.openAgent(thread, id, name);
                            }}
                          />
                        </OnDevice>
                      )}
                    </Show>
                  </Show>
                )}
              </RightPanel>
            </Show>
          </div>
        </Island>
        </PresenceContext.Provider>
        </DeviceTasksContext.Provider>
        </MovesContext.Provider>
        </DraftsContext.Provider>
        </LocalPagesContext.Provider>
        </LinksContext.Provider>
      </Frame>
      <PagePicture pages={pages} />
      <Show when={menu()} keyed>
        {(open) =>
          "groups" in open ? (
            <GroupMenu at={open.at} label={open.label} groups={open.groups} onClose={() => setMenu()} />
          ) : (
            <Menu at={open.at} label={open.label} entries={open.entries} onClose={() => setMenu()} />
          )
        }
      </Show>
      <Show when={(pickRequest()?.within?.disk ?? props.disk) !== undefined && pickRequest()} keyed>
        {(asked) => <FilePicker disk={asked.within?.disk ?? props.disk!} request={asked} projects={state.projects()} />}
      </Show>
      <BrowserQuestions browsing={browsing} />
      <Show when={asking()} keyed>
        {(ask) => {
          // What it asked for may have opened the next one.
          const close = () => setAsking((now) => (now === ask ? undefined : now));
          if (ask.kind === "rename")
            return (
              <RenameDialog
                title={ask.session.title}
                onRename={(title) => state.renameSession(ask.session.id, title)}
                onClose={close}
              />
            );
          if (ask.kind === "delete")
            return (
              <DeleteSessionDialog
                session={ask.session}
                device={hub.deviceOf(ask.session.id)?.name}
                leftHere={hub.movedTo(ask.session.id) !== undefined}
                check={() => state.deleteCheck(ask.session.id)}
                sizes={() => state.madeSizes(ask.session.id)}
                unsaved={openFiles.unsaved(ask.session.id)}
                editor={editorOpenIn([ask.session.id])}
                onDelete={(options) => deleteSession(ask.session, options)}
                onClose={close}
              />
            );
          if (ask.kind === "unsaved") {
            const { file } = ask;
            const tab: TabRef = { kind: "file", path: file.path };
            const closeIt = () => {
              state.closeTab(tab, file.sessionId);
              openFiles.forget(file.sessionId, file.path);
            };
            return (
              <UnsavedDialog
                name={file.path.split("/").pop()!}
                onSave={async () => {
                  const saved = await file.save();
                  if (saved) closeIt();
                  else if (state.selectedSession()?.id === file.sessionId) state.selectTab(tab);
                  return saved;
                }}
                onDrop={closeIt}
                onClose={close}
              />
            );
          }
          if (ask.kind === "startSettings")
            return (
              <StartSettingsDialog
                project={ask.project.name}
                settings={ask.settings}
                commands={ask.commands}
                pickFiles={() => pickUntracked(ask.project, (folder) => state.untracked(ask.project.id, folder))}
                onSave={async (skill, files) => {
                  await state.setStartSettings(ask.project.id, skill, files);
                  setSettingsSaved((times) => times + 1);
                }}
                onClose={close}
              />
            );
          if (ask.kind === "renameChat")
            return (
              <RenameDialog
                title={ask.thread.title}
                heading="Rename chat"
                onRename={(title) => state.renameChat(ask.thread.id, title)}
                onClose={close}
              />
            );
          if (ask.kind === "update")
            return (
              <ConfirmDialog
                title="Update and restart Feresa?"
                body={
                  ask.offered.seamless
                    ? [HANDS_OVER, ...going().filter((move) => !move.handing).map(whenStopped), ...filesStop(), ...simulatorsStop(), ...appsStop()]
                    : [
                        `${ask.running === "" ? "Nothing is running now." : `Running now: ${ask.running}.`} ${RESTART_STOPS}`,
                        // One being handed over from here carries on by itself after the restart.
                        ...going().filter((move) => move.arriving || !move.handing).map(whenStopped),
                        ...simulatorsStop(),
                        ...appsStop(),
                      ]
                }
                action="Update and restart"
                onConfirm={() => update(ask.offered)}
                onClose={close}
                secondary={
                  ask.running === "" && !ask.offered.seamless
                    ? undefined
                    : {
                        label: "Update when nothing is running",
                        onClick() {
                          updater!.waitForQuiet();
                          close();
                        },
                      }
                }
              />
            );
          if (ask.kind === "move")
            return (
              <MoveDialog
                title={ask.session.title}
                project={state.projects().find((p) => p.id === ask.session.project_id)?.name ?? "The project"}
                devices={devicesToMoveTo(ask.session.id)}
                picked={ask.device}
                check={(deviceId) => devices.check(ask.session.id, deviceId)}
                onMove={(answers) => devices.move({ session_id: ask.session.id, ...answers })}
                onClose={close}
              />
            );
          if (ask.kind === "take")
            return ask.from === "arriving" ? (
              <ConfirmDialog
                title={`Carry on here without ${ask.device}?`}
                body={[
                  `${ask.device} has not said that it let go, so it may still have this session, with newer work.`,
                  `If you carry on here, ${ask.device}’s copy locks the next time the two meet. Its files are left alone.`,
                ]}
                action="Carry on here"
                onConfirm={() => devices.take(ask.sessionId)}
                onClose={close}
              />
            ) : (
              <ConfirmDialog
                title="Use this session here again?"
                body={[
                  ask.from === "moved"
                    ? `${ask.device} has it now, maybe with newer work. This copy does not have that work.`
                    : `${ask.device} may already have it, but has not said so.`,
                  `If you go on here, ${ask.device}’s copy locks the next time the two meet. Its files are left alone.${ask.from === "moved" ? ` If ${ask.device} is on, moving the session back from there brings everything along.` : ""}`,
                ]}
                action="Use here again"
                onConfirm={() => devices.take(ask.sessionId)}
                onClose={close}
              />
            );
          if (ask.kind === "updateSimulators")
            return (
              <ConfirmDialog
                title="Update Feresa?"
                body={simulatorsStop().length + appsStop().length > 0 ? [...simulatorsStop(), ...appsStop()] : "Nothing would close any more."}
                action="Update"
                cancel="Not now"
                onConfirm={() => update(ask.offered)}
                onClose={close}
              />
            );
          if (ask.kind === "quit")
            return (
              <ConfirmDialog
                title="Quit Feresa?"
                body={quitStops().length > 0 ? quitStops() : ask.downloads.length + unkept().length > 0 ? undefined : "Nothing is running any more."}
                losses={[
                  { lead: UNKEPT, names: openFiles.unkept() },
                  {
                    lead:
                      ask.downloads.length === 1
                        ? "This download is not finished, and Quit stops it:"
                        : "These downloads are not finished, and Quit stops them:",
                    names: ask.downloads,
                  },
                ]}
                action="Quit"
                onConfirm={() => quit(shell!)}
                onClose={close}
              />
            );
          return (
            <RemoveProjectDialog
              name={ask.project.name}
              check={() => state.removeProjectCheck(ask.project.id)}
              unsaved={state
                .sessions()
                .filter((session) => session.project_id === ask.project.id)
                .flatMap((session) => openFiles.unsaved(session.id))}
              editor={editorOpenIn(state.sessions().flatMap((session) => (session.project_id === ask.project.id ? [session.id] : [])))}
              onRemove={(agreed) => state.removeProject(ask.project.id, agreed)}
              onClose={close}
            />
          );
        }}
      </Show>
    </ConnectionContext.Provider>
  );
}
