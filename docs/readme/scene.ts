/** The made-up work in the README's pictures; `pictures.mjs` puts it in place of `apps/desktop/src/dev/fixtures.ts`. */
import type { createFakeConnection } from "../../apps/desktop/src/client/fake";
import type { FileDiff } from "../../apps/desktop/src/protocol/FileDiff";
import type { GithubLabel } from "../../apps/desktop/src/protocol/GithubLabel";
import type { GithubSummary } from "../../apps/desktop/src/protocol/GithubSummary";
import type { Item } from "../../apps/desktop/src/protocol/Item";
import type { ItemBody } from "../../apps/desktop/src/protocol/ItemBody";
import type { Project } from "../../apps/desktop/src/protocol/Project";
import type { Session } from "../../apps/desktop/src/protocol/Session";
import type { Thread } from "../../apps/desktop/src/protocol/Thread";
import type { ThreadMeta } from "../../apps/desktop/src/protocol/ThreadMeta";
import type { ThreadSnapshot } from "../../apps/desktop/src/protocol/ThreadSnapshot";

type Seed = Parameters<typeof createFakeConnection>[0];

const SECOND = 1_000;
const MINUTE = 60 * SECOND;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;
const MB = 1024 ** 2;
const GB = 1024 ** 3;
const now = Date.now();

const project = (id: string, name: string, position: number): Project => ({
  id,
  name,
  path: `D:\\Code\\${id}`,
  is_git: true,
  github: { owner: "you", repo: id },
  position,
  collapsed: false,
  created_ms: now - 60 * DAY,
});
const kites = project("kite-shop", "Kite Shop", 0);
const weather = project("wind-map", "Wind Map", 1);
const notes = project("field-notes", "Field Notes", 2);

const url = (kind: "issues" | "pull", n: number) => `https://github.com/you/kite-shop/${kind}/${n}`;

const session = (id: string, of: Project, title: string, branch: string, ago: number, extra: Partial<Session> = {}): Session => ({
  id,
  project_id: of.id,
  title,
  workdir: `${of.path}\\.worktrees\\${branch}`,
  worktree: { branch, base: "main", made_by_feresa: true },
  branch,
  pinned: false,
  archived: false,
  unread: false,
  status: "idle",
  position: 0,
  created_ms: now - ago - HOUR,
  updated_ms: now - ago,
  ...extra,
});

const sessions = [
  session("cart", kites, "Keep the cart on reload", "keep-cart", 0, {
    status: "running",
    pinned: true,
    issue: { kind: "issue", number: 41, title: "The cart is empty after a reload", url: url("issues", 41), state: "open" },
    pull: { kind: "pull", number: 48, title: "Keep the cart after a reload", url: url("pull", 48), state: "open", head: "keep-cart" },
  }),
  session("passkeys", kites, "Sign in with a passkey", "passkeys", 2 * MINUTE, { status: "needs_you", pinned: true }),
  session("photos", kites, "Load photos faster", "fast-photos", 9 * MINUTE, { unread: true }),
  session("sizes", kites, "Size guide for delta kites", "size-guide", 3 * HOUR),
  session("gusts", weather, "Show gusts on the map", "gusts", MINUTE, { status: "running" }),
  session("tiles", weather, "Map tiles go missing", "fix-tiles", 5 * HOUR, { status: "failed" }),
  session("offline", notes, "Write notes offline", "offline", 20 * HOUR),
].map((s, position) => ({ ...s, position }));

const threadStatus: Record<Session["status"], Thread["status"]> = {
  idle: "idle",
  running: "running",
  needs_you: "needs_approval",
  failed: "failed",
};
const threads = sessions.map(
  (s): Thread => ({
    id: `${s.id}-claude`,
    session_id: s.id,
    agent: "claude",
    title: "Claude Code",
    status: threadStatus[s.status],
    unread: s.unread,
    created_ms: s.created_ms,
    updated_ms: s.updated_ms,
  }),
);

const efforts = ["Low", "Medium", "High"].map((label) => ({ id: label.toLowerCase(), label }));
const meta: ThreadMeta = {
  model: "opus",
  effort: "high",
  mode: "acceptEdits",
  models: [
    { id: "opus", label: "Opus" },
    { id: "sonnet", label: "Sonnet" },
  ],
  efforts,
  model_efforts: [
    { model: "opus", efforts },
    { model: "sonnet", efforts },
  ],
  modes: [
    { id: "default", label: "Ask before edits" },
    { id: "acceptEdits", label: "Edit without asking" },
  ],
  slash_commands: [],
  context: { used_tokens: 61_400, max_tokens: 200_000 },
  rate_limits: [
    { label: "5 h", used_percent: 23, resets_ms: now + 3 * HOUR },
    { label: "Week", used_percent: 38, resets_ms: now + 4 * DAY },
  ],
  mcp_servers: [],
  account: "subscription",
};

const step = (kind: "read" | "edit" | "command" | "search", title: string, detail: string, duration_ms: number): ItemBody => ({
  type: "tool_step",
  kind,
  title,
  detail,
  status: "done",
  input: {},
  duration_ms,
});
const said = (text: string): ItemBody => ({ type: "user_message", text, images: [], mentions: [], queued: false });
const reply = (text: string, streaming = false): ItemBody => ({ type: "assistant_text", text, streaming });

const cartChat: ItemBody[] = [
  { ...said("The cart is empty after a reload. Keep it for a week, and add a test."), worked: { ms: 96_000, since_ms: now - 96_000 } } as ItemBody,
  step("search", "Searched for", "useCart(", 40),
  step("read", "Read", "src/cart/store.ts", 12),
  reply(
    "The cart lives only in memory, so a reload starts an empty one. I save it on every change and read it back at the start:\n\n```ts\nexport function loadCart(): Cart {\n  const kept = storage.get<Cart>(\"cart\");\n  if (!kept || kept.savedAt < Date.now() - WEEK) return emptyCart();\n  return kept;\n}\n```\n\nA cart older than **a week** starts empty, and a kite that sold out meanwhile says so in place of vanishing.",
  ),
  step("edit", "Edited", "src/cart/store.ts", 30),
  step("edit", "Edited", "src/cart/CartPage.tsx", 30),
  {
    type: "todo",
    entries: [
      { text: "Save the cart on every change", status: "done" },
      { text: "Read it back at the start", status: "done" },
      { text: "Say when a kite sold out", status: "done" },
      { text: "Test a reload in the browser", status: "in_progress" },
      { text: "Update the pull request", status: "pending" },
    ],
  },
  { type: "subagent", label: "Review the change", prompt: "Review the diff on this branch.", status: "running", background: true, latest_step: "Reading src/cart/store.ts" },
  reply("The unit tests pass. I reload the page with two kites in the cart while the review runs.", true),
];

const passkeyChat: ItemBody[] = [
  { ...said("Let people sign in with a passkey."), worked: { ms: 41_000 } } as ItemBody,
  step("read", "Read", "src/auth/signIn.ts", 12),
  reply("The server can already check a passkey. What is missing is the button, and a way back for people who lose theirs."),
  {
    type: "question",
    state: "pending",
    prompts: [
      {
        header: "Way back",
        question: "How does somebody get in who lost their passkey?",
        multi_select: false,
        options: [
          { label: "A link by email", description: "Nothing to set up, and everybody has an address here" },
          { label: "Recovery codes", description: "Ten codes, shown once when the passkey is made" },
        ],
      },
    ],
  },
];

const photoChat: ItemBody[] = [
  { ...said("The photos take three seconds on a phone."), worked: { ms: 312_000, outcome: "completed" } } as ItemBody,
  reply("**The start page shows its photos in 0.4 s on a phone.** Each one comes at the size it is shown, and those further down load on the way there."),
];

const chats: Record<string, ItemBody[]> = { cart: cartChat, passkeys: passkeyChat, photos: photoChat };
const snapshots: Record<string, ThreadSnapshot> = Object.fromEntries(
  threads.map((thread) => {
    const items = (chats[thread.session_id] ?? []).map(
      (body, i, all): Item => ({ id: `${thread.id}-${i}`, at_ms: now - (all.length - i) * 10 * SECOND, body }),
    );
    return [thread.id, { thread, seq: 0, total_items: items.length, first_index: 0, items, meta: { ...meta } }];
  }),
);
snapshots["cart-claude"]!.meta.background_tasks = [
  { id: "review", kind: "agent", name: "Review the change", detail: "code-reviewer", item_id: "cart-claude-7", started_ms: now - 38 * SECOND },
  { id: "dev", kind: "command", name: "Start the dev server", detail: "npm run dev", started_ms: now - 4 * MINUTE },
];

const diff = (path: string, change: FileDiff["change"], start: number, text: string): FileDiff => {
  const kinds = { "+": "add", "-": "del", " ": "context" } as const;
  const lines = text.split("\n").map((line) => ({ kind: kinds[line[0] as keyof typeof kinds], text: line.slice(1) }));
  const count = (not: "add" | "del") => lines.filter((line) => line.kind !== not).length;
  return {
    path,
    change,
    added: lines.filter((line) => line.kind === "add").length,
    removed: lines.filter((line) => line.kind === "del").length,
    truncated: false,
    hunks: [{ old_start: change === "added" ? 0 : start, old_lines: count("add"), new_start: start, new_lines: count("del"), lines }],
  };
};
const diffs = [
  diff(
    "src/photos/Photo.tsx",
    "modified",
    6,
    ` export function Photo(props: { photo: Photo; eager?: boolean }) {
+  const widths = [320, 640, 1280];
   return (
     <img
-      src={props.photo.url}
+      src={sized(props.photo, 640)}
+      srcset={widths.map((w) => \`\${sized(props.photo, w)} \${w}w\`).join()}
+      sizes="(max-width: 700px) 100vw, 33vw"
+      loading={props.eager ? "eager" : "lazy"}
       alt={props.photo.alt}
     />
   );`,
  ),
  diff(
    "src/photos/sized.ts",
    "added",
    1,
    `+/** The photo at a width the server keeps ready. */
+export const sized = (photo: Photo, width: number) =>
+  \`/photos/\${photo.id}-\${width}.webp\`;`,
  ),
  diff(
    "src/pages/Home.tsx",
    "modified",
    18,
    `   <For each={kites()}>
-    {(kite) => <Photo photo={kite.photo} />}
+    {(kite, i) => <Photo photo={kite.photo} eager={i() < 3} />}
   </For>`,
  ),
];

const label = (name: string, color: string): GithubLabel => ({ name, color });
const bug = label("bug", "ff9592");
const shop = label("shop", "c2e4ff");
const idea = label("idea", "b9a7ff");
const speed = label("speed", "ffd479");
const summary = (kind: "issue" | "pull", number: number, title: string, ago: number, extra: Partial<GithubSummary> = {}): GithubSummary => ({
  kind,
  number,
  title,
  state: "open",
  draft: false,
  author: "you",
  created_ms: now - ago,
  updated_ms: now - ago,
  comments: 0,
  labels: [],
  url: url(kind === "issue" ? "issues" : "pull", number),
  ...extra,
});
const issues = [
  summary("issue", 47, "Show the wind a kite needs on its page", 40 * MINUTE, { labels: [idea, shop], comments: 2 }),
  summary("issue", 46, "Search finds nothing with an accent", 2 * HOUR, { labels: [bug] }),
  summary("issue", 44, "Photos take three seconds on a phone", 6 * HOUR, { labels: [speed], comments: 4, session_id: "photos" }),
  summary("issue", 41, "The cart is empty after a reload", DAY, { labels: [bug, shop], comments: 1, session_id: "cart" }),
  summary("issue", 39, "Sign in with a passkey", 2 * DAY, { labels: [idea], comments: 3, session_id: "passkeys" }),
  summary("issue", 36, "A size guide for delta kites", 4 * DAY, { labels: [shop], session_id: "sizes" }),
  summary("issue", 33, "Order emails land in spam", 6 * DAY, { labels: [bug], comments: 5 }),
  summary("issue", 30, "Gift cards", 9 * DAY, { labels: [idea, shop] }),
];
const pulls = [
  summary("pull", 48, "Keep the cart after a reload", 3 * MINUTE, { checks: { state: "pending", passed: 4, failed: 0, pending: 2 }, session_id: "cart" }),
];

const MADE: Partial<Seed> = {
  changes: {
    photos: {
      is_git: true,
      base: "main",
      files: diffs.map(({ path, change, added, removed }) => ({ path, change, added, removed, binary: false, uncommitted: false })),
    },
  },
  diffs: Object.fromEntries(diffs.map((d) => [d.path, d])),
};

export const fixtures: Seed = {
  projects: [kites, weather, notes],
  sessions,
  threads,
  snapshots,
  ...MADE,
  files: ["package.json", "src/cart/CartPage.tsx", "src/cart/store.test.ts", "src/cart/store.ts"],
  github: {
    status: { state: "ready", login: "you" },
    counts: { issues: issues.length, pulls: pulls.length },
    meta: { labels: [bug, shop, idea, speed], assignees: ["you"], milestones: [], default_branch: "main", viewer: "you" },
    pages: { issue: issues, pull: pulls },
  },
  load: {
    cpu: 22,
    threads: 24,
    ram_used: 12.4 * GB,
    ram_total: 31.9 * GB,
    drives: [{ letter: "D", free: 535 * GB, total: 787 * GB, low: false }],
    temp_drive: "D",
    cpu_high: false,
    ram_high: false,
  },
  phone: { phones: [{ id: "iphone", name: "iPhone", paired_ms: now - 20 * DAY, last_seen_ms: now, link: "same_network" }] },
  programs: {
    "cart-claude": {
      programs: [
        {
          id: "8120",
          pid: 8120,
          kind: "command",
          name: "Start the dev server",
          command: "npm run dev",
          title: "Start the dev server",
          started_ms: now - 4 * MINUTE,
          cpu: 3,
          ram: 212 * MB,
          inside: [{ id: "8133", pid: 8133, name: "node vite", cpu: 3, ram: 212 * MB }],
        },
      ],
      unsure: [],
    },
  },
};

export const startPicks = {};
const fine = (what: string, says: string) => ({ what, state: "fine" as const, says });
/** The ids are those of the made-up devices in `client/fake.ts`. */
export const checkUps: Seed["checkUps"] = [
  {
    of: { type: "here" },
    reached: true,
    last: { checked_ms: now, lines: [fine("Claude Code", "Signed in"), fine("GitHub CLI", "Signed in"), fine("Disk", "535 GB free on D:")] },
  },
  {
    of: { type: "paired", device_id: "5f0c".repeat(16) },
    reached: true,
    last: { checked_ms: now, lines: [fine("Claude Code", "Signed in"), fine("GitHub CLI", "Signed in"), fine("Disk", "210 GB free on C:")] },
  },
];
