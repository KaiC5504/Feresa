import { createSignal } from "solid-js";
import { fakeCode } from "../dev/fakeCode";
import type { Bookmark } from "../protocol/Bookmark";
import type { Changes } from "../protocol/Changes";
import type { DownloadRecord } from "../protocol/DownloadRecord";
import type { FileDiff } from "../protocol/FileDiff";
import type { GithubCounts } from "../protocol/GithubCounts";
import type { GithubIssue } from "../protocol/GithubIssue";
import type { GithubKind } from "../protocol/GithubKind";
import type { GithubLink } from "../protocol/GithubLink";
import type { GithubMeta } from "../protocol/GithubMeta";
import type { GithubPage } from "../protocol/GithubPage";
import type { GithubPull } from "../protocol/GithubPull";
import type { GithubStatus } from "../protocol/GithubStatus";
import type { GithubSummary } from "../protocol/GithubSummary";
import type { ImageInput } from "../protocol/ImageInput";
import type { IssueDraft } from "../protocol/IssueDraft";
import type { Load } from "../protocol/Load";
import type { MadeCheck } from "../protocol/MadeCheck";
import type { MadeSize } from "../protocol/MadeSize";
import type { Events, Methods } from "../protocol/methods";
import { PROTOCOL_VERSION } from "../protocol/methods";
import type { PageVisit } from "../protocol/PageVisit";
import type { PairedPhone } from "../protocol/PairedPhone";
import type { PhoneStatus } from "../protocol/PhoneStatus";
import type { PrPreview } from "../protocol/PrPreview";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import type { SlashCommand } from "../protocol/SlashCommand";
import type { Terminal } from "../protocol/Terminal";
import type { Thread } from "../protocol/Thread";
import type { ThreadSnapshot } from "../protocol/ThreadSnapshot";
import type { WorktreeCheck } from "../protocol/WorktreeCheck";
import { firstPosition, groupOf, reorder } from "../state/order";
import { type Connection, RpcFailure } from "./connection";

export type FakeConnection = Connection & {
  /** Delivers on a microtask, as a frame from the socket would; `thread.event` only for opened threads. */
  emit<E extends keyof Events>(event: E, data: Events[E]): void;
  calls: { method: string; params: unknown }[];
  /** Threads whose events this connection receives: opened and not closed since. */
  subscribed: ReadonlySet<string>;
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

const PAGE = 30;
const CODE_MS = 5 * 60_000;

type Answers = { [M in keyof Methods]?: (params: Methods[M]["params"]) => Methods[M]["result"] };

export function createFakeConnection(seed: {
  projects: Project[];
  sessions: Session[];
  threads: Thread[];
  snapshots: Record<string, ThreadSnapshot>;
  terminals?: Terminal[];
  files?: string[];
  /** What `project.commands` answers per project; none unless given. */
  commands?: Record<string, SlashCommand[]>;
  images?: Record<string, ImageInput>;
  /** What `github.image` answers with `full`; the page's copy otherwise. */
  fullImages?: Record<string, ImageInput>;
  /** What `session.delete_check` reports per session; a worktree Feresa made otherwise has nothing to lose. */
  deleteChecks?: Record<string, WorktreeCheck>;
  /** What each session made besides its own worktree, and what `session.made_sizes` answers. */
  made?: Record<string, MadeCheck[]>;
  madeSizes?: Record<string, MadeSize[]>;
  /** What `changes.list` reports per session, and `changes.diff` per path. */
  changes?: Record<string, Changes>;
  diffs?: Record<string, FileDiff>;
  github?: FakeGithub;
  drafts?: IssueDraft[];
  /** What the core kept of the browser's pages; `visits` counts as one unless given. */
  browser?: { history?: (PageVisit & { visits?: number })[]; bookmarks?: Bookmark[]; downloads?: DownloadRecord[] };
  phone?: Partial<PhoneStatus>;
  /** What `load.watch` answers; nothing read yet unless given. */
  load?: Load;
}): FakeConnection {
  const changes = { ...seed.changes };
  let projects = [...seed.projects];
  let sessions = [...seed.sessions];
  let threads = [...seed.threads];
  const snapshots = { ...seed.snapshots };
  let terminals = [...(seed.terminals ?? [])];
  /** Each terminal's output so far, which an attach returns. */
  const scrollback: Record<string, string> = {};
  const subscribed = new Set<string>();
  const github = structuredClone(seed.github ?? {});
  const pages: Record<GithubKind, GithubSummary[]> = {
    issue: [...(github.pages?.issue ?? [])],
    pull: [...(github.pages?.pull ?? [])],
  };
  let drafts = [...(seed.drafts ?? [])];
  let pageVisits = (seed.browser?.history ?? []).map((v) => ({ ...v, visits: v.visits ?? 1 }));
  let bookmarks = [...(seed.browser?.bookmarks ?? [])];
  let downloads = [...(seed.browser?.downloads ?? [])];
  let phone: PhoneStatus = { phones: [], ...structuredClone(seed.phone) };
  let nextId = 1;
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
  function changed<E extends keyof Events>(event: E, data: Events[E]): Events[E] {
    emit(event, data);
    return data;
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

  const asHtml = (text: string) => (text === "" ? "" : `<p>${text.replaceAll("&", "&amp;").replaceAll("<", "&lt;")}</p>`);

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
    const item = { summary, body_html: asHtml(more.body ?? ""), assignees: more.assignees ?? [], timeline: [], more_on_github: false };
    if (kind === "issue") github.issues = { ...github.issues, [number]: { ...item, linked: [] } };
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

  const openDraft = (id: string) => {
    const draft = draftNamed(id);
    if (draft.state !== "draft") throw new RpcFailure("conflict", `That draft was already ${draft.state}.`);
    return draft;
  };

  const eachOnce = (ids: string[]) => {
    if (new Set(ids).size !== ids.length) throw new RpcFailure("bad_request", "An id is given twice.");
  };

  const phoneChanged = (next: PhoneStatus) => changed("phone.changed", (phone = next));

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
    "project.remove": ({ project_id }) => {
      if (!projects.some((p) => p.id === project_id))
        throw new RpcFailure("not_found", "That project is not in Feresa.");
      const gone = new Set(sessions.filter((s) => s.project_id === project_id).map((s) => s.id));
      projects = projects.filter((p) => p.id !== project_id);
      sessions = sessions.filter((s) => !gone.has(s.id));
      threads = threads.filter((t) => !gone.has(t.session_id));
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
        workdir: worktree ? `${project.path}-worktrees\\${id}` : project.path,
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
      if (!worktree?.made_by_feresa) return made === undefined ? {} : { id, made };
      return {
        id,
        made,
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
    "session.made_sizes": ({ session_id }) => seed.madeSizes?.[session_id] ?? [],
    "session.delete": ({ session_id }) => {
      sessionNamed(session_id);
      sessions = sessions.filter((s) => s.id !== session_id);
      threads = threads.filter((t) => t.session_id !== session_id);
      terminals = terminals.filter((t) => t.session_id !== session_id);
      emit("session.removed", { session_id });
      return {};
    },
    "thread.list": ({ session_id }) => threads.filter((t) => t.session_id === session_id),
    "thread.create": ({ session_id, agent }) => {
      sessionNamed(session_id);
      const now = Date.now();
      const created: Thread = {
        id: `fake-thread-${nextId++}`,
        session_id,
        agent,
        title: agent === "claude" ? "Claude Code" : "Codex",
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
      const renamed = { ...found, title };
      threads = threads.map((t) => (t.id === thread_id ? renamed : t));
      return changed("thread.changed", renamed);
    },
    "load.watch": ({ on }) => (on ? (seed.load ?? null) : null),
    "core.shutdown": () => ({}),
    "core.handover": () => ({}),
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
        if (groupOf(seen.status, true) !== groupOf(seen.status, seen.unread)) {
          seen.position = firstPosition(sessions);
          sessions = sessions.map((s) => (s.id === seen.id ? { ...s, position: seen.position } : s));
        }
        changed("session.changed", seen);
      }
      return {};
    },
    "thread.open": ({ thread_id, tail }) => {
      const snapshot = snapshots[thread_id];
      if (snapshot === undefined) throw new RpcFailure("not_found", `no thread ${thread_id}`);
      subscribed.add(thread_id);
      if (tail === undefined || tail >= snapshot.items.length) return snapshot;
      const first = snapshot.items.length - tail;
      return { ...snapshot, first_index: snapshot.first_index + first, items: snapshot.items.slice(first) };
    },
    "thread.items": ({ thread_id, start, limit }) => {
      const snapshot = snapshots[thread_id];
      if (snapshot === undefined) throw new RpcFailure("not_found", `no thread ${thread_id}`);
      const from = start - snapshot.first_index;
      return snapshot.items.slice(Math.max(0, from), Math.max(0, from + limit));
    },
    "thread.send": () => ({ item_id: `fake-item-${nextId++}` }),
    "thread.stop": () => ({}),
    "thread.send_now": () => ({}),
    "thread.stop_task": () => ({}),
    "thread.prewarm": () => ({}),
    "thread.retry": () => ({}),
    "thread.set_model": () => ({}),
    "thread.set_mode": () => ({}),
    "thread.remote_control": () => ({}),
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
    "thread.answer_question": () => ({}),
    "thread.answer_plan": () => ({}),
    "files.search": ({ query, limit }) =>
      (seed.files ?? []).filter((f) => f.toLowerCase().includes(query.toLowerCase())).slice(0, limit),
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
    "terminal.create": ({ session_id }) => {
      sessionNamed(session_id);
      const taken = new Set(terminals.filter((t) => t.session_id === session_id).map((t) => t.title));
      let n = 1;
      while (taken.has(n === 1 ? "Terminal" : `Terminal ${n}`)) n++;
      const created: Terminal = {
        id: `fake-terminal-${nextId++}`,
        session_id,
        title: n === 1 ? "Terminal" : `Terminal ${n}`,
        shell: "pwsh.exe",
        status: "running",
        created_ms: Date.now(),
      };
      terminals.push(created);
      return changed("terminal.changed", created);
    },
    "terminal.attach": ({ terminal_id }) => ({
      terminal: terminalNamed(terminal_id),
      scrollback: scrollback[terminal_id] ?? "",
    }),
    "terminal.detach": () => ({}),
    "terminal.input": ({ terminal_id }) => {
      terminalNamed(terminal_id);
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
    "github.status": () => github.status ?? { state: "ready", login: viewer() },
    "github.counts": () =>
      github.counts ?? {
        issues: pages.issue.filter((s) => s.state === "open").length,
        pulls: pages.pull.filter((s) => s.state === "open").length,
      },
    "github.meta": () => github.meta ?? { labels: [], assignees: [], default_branch: "main", viewer: viewer() },
    "github.list": ({ kind, closed, query, cursor, cached }) => {
      if (cached) return keptOr(cursor === undefined && query === "" && !closed ? github.kept?.pages?.[kind] : undefined);
      const words = query
        .toLowerCase()
        .split(/\s+/)
        .filter((w) => w !== "" && !w.includes(":"));
      const matching = pages[kind].filter(
        (s) => (s.state === "open") !== closed && words.every((w) => s.title.toLowerCase().includes(w)),
      );
      const from = cursor === undefined ? 0 : Number(cursor);
      const next = from + PAGE;
      return {
        items: matching.slice(from, next),
        total: matching.length,
        ...(next < matching.length ? { cursor: String(next) } : {}),
      };
    },
    "github.issue": ({ number, cached }) => {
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
    "github.pull_files": ({ number, cached }) => (cached ? keptOr(github.kept?.files?.[number]) : (github.files?.[number] ?? [])),
    "github.summary": ({ kind, number }) => summaryOf(kind, number),
    "github.create_issue": ({ project_id, title, body, labels, assignees }) =>
      open(project_id, "issue", title, labels, { body, assignees }),
    // Claude's run as the fake claude answers it, labels checked against the project's as the core does.
    "github.write_issue": ({ text }) => {
      if (text.trim() === "") throw new RpcFailure("bad_request", "Describe the problem first.");
      const known = new Set((github.meta?.labels ?? []).map((label) => label.name));
      return {
        title: "Fake issue from a description",
        body: `Written by the fake claude from: ${text.trim()}`,
        labels: ["bug", "made-up-label"].filter((name) => known.has(name)),
      };
    },
    "github.write_issue_stop": () => ({}),
    "github.comment": ({ number, body }) => {
      const comment = {
        id: `fake-comment-${nextId++}`,
        author: viewer(),
        created_ms: Date.now(),
        body_html: `<p>${body.replaceAll("&", "&amp;").replaceAll("<", "&lt;")}</p>`,
      };
      const item = github.issues?.[number] ?? github.pulls?.[number];
      item?.timeline.push({ type: "comment", ...comment });
      return comment;
    },
    "github.set_state": ({ kind, number, open: reopen }) => {
      const summary: GithubSummary = {
        ...summaryOf(kind, number),
        state: reopen ? "open" : kind === "issue" ? "completed" : "closed",
      };
      replaceSummary(summary);
      return summary;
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
    "draft.list": ({ project_id }) =>
      drafts
        .filter((d) => d.project_id === project_id && d.state === "draft")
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
      const posted = open(draft.project_id, "issue", draft.title, draft.labels, { body: draft.body, assignees: draft.assignees });
      return saveDraft({ ...draft, state: "posted", posted, updated_ms: Date.now() });
    },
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
      if (!phone.phones.some((p) => p.id === phone_id)) throw new RpcFailure("not_found", "That iPhone is not paired.");
      return phoneChanged({ ...phone, phones: phone.phones.filter((p) => p.id !== phone_id) });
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
