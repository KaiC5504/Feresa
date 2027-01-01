import { render } from "@solidjs/testing-library";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection, type FakeConnection } from "../client/fake";
import { CHAT_THREAD_ID, chatFixtures, chatSnapshot } from "../dev/chatFixtures";
import type { AfterMerge } from "../protocol/AfterMerge";
import type { AccountKind } from "../protocol/AccountKind";
import type { FolderCheck } from "../protocol/FolderCheck";
import type { ForkCheck } from "../protocol/ForkCheck";
import type { IssueDraft } from "../protocol/IssueDraft";
import type { Item } from "../protocol/Item";
import type { ItemBody } from "../protocol/ItemBody";
import type { MadeSize } from "../protocol/MadeSize";
import type { ReadMark } from "../protocol/ReadMark";
import type { RewindFiles } from "../protocol/RewindFiles";
import type { SkillFileShown } from "../protocol/SkillFileShown";
import type { SkillProposal } from "../protocol/SkillProposal";
import type { ThreadEvent } from "../protocol/ThreadEvent";
import type { ThreadMeta } from "../protocol/ThreadMeta";
import type { ThreadStatus } from "../protocol/ThreadStatus";
import { MovesContext, type MovesEnv, useMoves } from "../devices/context";
import { ChatView } from "./ChatView";
import { PresenceContext } from "./news";
import type { ThreadStore } from "./threadStore";
import { DraftsContext, type DraftsEnv, useDraftsEnv } from "../drafts/context";
import { type OpenSettings, SettingsContext } from "../settings/context";

/** jsdom has no layout: every element reports this viewport height, and items measure as nothing. */
export const VIEWPORT_H = 800;

class StubResizeObserver {
  observe() {}
  unobserve() {}
  disconnect() {}
}

export function stubLayout() {
  globalThis.ResizeObserver ??= StubResizeObserver as unknown as typeof ResizeObserver;
  Object.defineProperty(HTMLElement.prototype, "clientHeight", {
    configurable: true,
    get(this: HTMLElement) {
      return this.classList.contains("chat-scroll") ? VIEWPORT_H : 0;
    },
  });
  Object.defineProperty(HTMLElement.prototype, "scrollHeight", {
    configurable: true,
    get(this: HTMLElement) {
      if (!this.classList.contains("chat-scroll")) return 0;
      const space = this.querySelector<HTMLElement>(".chat-space");
      return Math.max(VIEWPORT_H, Number.parseFloat(space?.style.height ?? "0"));
    },
  });
}

export const nextFrame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));

/** Lets pending requests settle and one frame of queued events apply. */
export async function settle() {
  for (let i = 0; i < 3; i++) await Promise.resolve();
  await nextFrame();
  for (let i = 0; i < 3; i++) await Promise.resolve();
}

export function makeItem(id: string, body: ItemBody, extra: Partial<Item> = {}): Item {
  return { id, at_ms: 0, body, ...extra };
}

export function renderChat(
  options: {
    items?: Item[];
    account?: AccountKind | null;
    count?: number;
    workdir?: string;
    meta?: Partial<ThreadMeta>;
    drafts?: DraftsEnv;
    folders?: FolderCheck[];
    folderSizes?: MadeSize[];
    /** What Claude drafted, by the core. */
    issueDrafts?: IssueDraft[];
    skills?: SkillProposal[];
    skillLock?: Parameters<typeof createFakeConnection>[0]["skillLock"];
    onSettings?: OpenSettings;
    afterMerges?: AfterMerge[];
    skillFiles?: Record<string, SkillFileShown>;
    rewinds?: Record<string, RewindFiles>;
    fork?: ForkCheck;
    onFork?(threadId: string, itemId: string, newSession: boolean): Promise<void>;
    onOpenAgent?(threadId: string, itemId: string, name: string): void;
    onOpenChat?(threadId: string): void;
    /** How far the owner has read the chat. */
    read?: ReadMark;
    status?: ThreadStatus;
    /** Whether the owner has the chat in front of them. */
    present?: () => boolean;
    moves?: Partial<MovesEnv>;
    /** The agent whose tab is in front. */
    agent?: () => string | undefined;
  } = {},
) {
  const seed = chatFixtures({ count: options.count ?? 40 });
  if (options.items !== undefined || options.account !== undefined) {
    seed.snapshots[CHAT_THREAD_ID] = chatSnapshot(
      options.items ?? seed.snapshots[CHAT_THREAD_ID]!.items,
      options.account === undefined ? "subscription" : options.account,
    );
  }
  const snapshot = seed.snapshots[CHAT_THREAD_ID]!;
  snapshot.meta = { ...snapshot.meta, ...options.meta };
  if (options.read !== undefined) snapshot.thread = { ...snapshot.thread, read: options.read };
  if (options.status !== undefined) snapshot.thread = { ...snapshot.thread, status: options.status };
  const conn: FakeConnection = createFakeConnection({
    ...seed,
    folders: options.folders,
    folderSizes: options.folderSizes,
    drafts: options.issueDrafts,
    skills: options.skills,
    skillLock: options.skillLock,
    afterMerges: options.afterMerges,
    skillFiles: options.skillFiles,
    rewinds: options.rewinds,
    fork: options.fork,
  });
  let seq = 0;
  let store: ThreadStore | undefined;
  const hold = (open: ThreadStore) => {
    store = open;
    return () => {};
  };
  const view = render(() => (
    <ConnectionContext.Provider value={conn}>
      <MovesContext.Provider value={{ ...useMoves(), ...options.moves }}>
        <DraftsContext.Provider value={options.drafts ?? useDraftsEnv()}>
          <SettingsContext.Provider value={options.onSettings ?? (() => {})}>
          <PresenceContext.Provider value={options.present ?? (() => true)}>
            <ChatView threadId={CHAT_THREAD_ID} agent={options.agent?.()} workdir={options.workdir} onStore={hold} onFork={options.onFork} onOpenAgent={options.onOpenAgent} onOpenChat={options.onOpenChat} />
          </PresenceContext.Provider>
          </SettingsContext.Provider>
        </DraftsContext.Provider>
      </MovesContext.Provider>
    </ConnectionContext.Provider>
  ));
  const emit = (event: ThreadEvent, at = ++seq) => {
    seq = at;
    conn.emit("thread.event", { thread_id: CHAT_THREAD_ID, seq: at, event });
  };
  return { ...view, conn, seed, emit, store: () => store! };
}
