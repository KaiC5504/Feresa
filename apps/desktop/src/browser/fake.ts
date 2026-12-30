import type { BrowserShell, Copied, Download, LiveTold, OpenedPage, PageAsk, PageKey, PagePicture, PageState, ToolEvent } from "./shell";
import { isLocal } from "./site";

export type FakeBrowser = BrowserShell & {
  /** Each call's method and arguments. */
  calls: [string, ...unknown[]][];
  /** What a page answers the tools, by method; nothing it was not given. */
  answers: Record<string, (params: Record<string, unknown>, page: string) => unknown>;
  emit: {
    state(state: PageState): void;
    opened(page: OpenedPage): void;
    closed(id: string): void;
    soundLost(): void;
    key(key: PageKey): void;
    pressed(): void;
    ask(ask: PageAsk): void;
    askGone(ask: number): void;
    download(download: Download): void;
    notice(text: string): void;
    copied(copied: Copied): void;
    picture(picture: { id: string; data: string }): void;
    live(picture: PagePicture & { id: string }): void;
    liveTold(told: LiveTold): void;
    liveOver(): void;
    tool(event: ToolEvent): void;
  };
};

function channel<T>() {
  const handlers = new Set<(payload: T) => void>();
  return {
    emit(payload: T) {
      for (const handler of handlers) handler(payload);
    },
    on(handler: (payload: T) => void) {
      handlers.add(handler);
      return () => void handlers.delete(handler);
    },
  };
}

function finished(id: string, url: string, can_go_back: boolean): PageState {
  return {
    id,
    url,
    title: url,
    loading: false,
    can_go_back,
    can_go_forward: false,
    zoom: 1,
    full_screen: false,
    gone: false,
  };
}

/** Stands in for the shell where there is none: every page loads at once, at the address as typed. */
/** `files` are the local pages there are: the path a chat gives and the address it opens as. */
export function createFakeBrowser(files: Record<string, string> = {}): FakeBrowser {
  const calls: FakeBrowser["calls"] = [];
  const state = channel<PageState>();
  const opened = channel<OpenedPage>();
  const closed = channel<string>();
  const soundLost = channel<void>();
  const key = channel<PageKey>();
  const pressed = channel<void>();
  const ask = channel<PageAsk>();
  const askGone = channel<number>();
  const download = channel<Download>();
  const notice = channel<string>();
  const copied = channel<Copied>();
  const picture = channel<{ id: string; data: string }>();
  const live = channel<PagePicture & { id: string }>();
  const liveTold = channel<LiveTold>();
  const liveOver = channel<void>();
  const tool = channel<ToolEvent>();
  const answers: FakeBrowser["answers"] = {};

  const open = new Set<string>();
  const showsAds = new Set<string>();
  const unfinished = new Map<string, Download>();

  /** The shell's events come after the call that caused them, never during it. */
  async function load(id: string, url: string) {
    const canGoBack = open.has(id);
    open.add(id);
    await Promise.resolve();
    state.emit(finished(id, url, canGoBack));
  }

  return {
    engine: "Edge",
    calls,
    answers,
    emit: {
      state: state.emit,
      opened(page) {
        open.add(page.id);
        opened.emit(page);
      },
      closed: closed.emit,
      soundLost: soundLost.emit,
      key: key.emit,
      pressed: pressed.emit,
      ask: ask.emit,
      askGone: askGone.emit,
      download(told) {
        if (told.state === "running" || told.state === "paused") unfinished.set(told.id, told);
        else unfinished.delete(told.id);
        download.emit(told);
      },
      notice: notice.emit,
      copied: copied.emit,
      picture: picture.emit,
      live: live.emit,
      liveTold: liveTold.emit,
      liveOver: liveOver.emit,
      tool: tool.emit,
    },
    async open(...args) {
      calls.push(["open", ...args]);
      await load(args[0], args[1]);
    },
    async place(...args) {
      calls.push(["place", ...args]);
    },
    async focus(...args) {
      calls.push(["focus", ...args]);
    },
    async holes(...args) {
      calls.push(["holes", ...args]);
    },
    async still(...args) {
      calls.push(["still", ...args]);
      return "data:image/jpeg;base64,/9j/";
    },
    async go(...args) {
      calls.push(["go", ...args]);
      await load(args[0], args[1]);
    },
    async act(...args) {
      calls.push(["act", ...args]);
    },
    async sound(...args) {
      calls.push(["sound", ...args]);
    },
    async find(...args) {
      calls.push(["find", ...args]);
      return { at: 0, of: 0 };
    },
    async endFind(...args) {
      calls.push(["endFind", ...args]);
    },
    async close(...args) {
      calls.push(["close", ...args]);
      open.delete(args[0]);
    },
    async localPages(...args) {
      calls.push(["localPages", ...args]);
      return args[1].map((path) => files[path] ?? null);
    },
    async answer(...args) {
      calls.push(["answer", ...args]);
    },
    async permissions(...args) {
      calls.push(["permissions", ...args]);
      return [];
    },
    async setPermission(...args) {
      calls.push(["setPermission", ...args]);
    },
    async blocksAds(...args) {
      calls.push(["blocksAds", ...args]);
      return isLocal(args[0]) ? null : !showsAds.has(args[0]);
    },
    async setBlocksAds(...args) {
      calls.push(["setBlocksAds", ...args]);
      if (args[1]) showsAds.delete(args[0]);
      else showsAds.add(args[0]);
    },
    async downloads() {
      calls.push(["downloads"]);
      return [...unfinished.values()];
    },
    async downloadAct(...args) {
      calls.push(["downloadAct", ...args]);
    },
    async forgetDownloads() {
      calls.push(["forgetDownloads"]);
    },
    async clearCookies(...args) {
      calls.push(["clearCookies", ...args]);
    },
    async fromChrome() {
      calls.push(["fromChrome"]);
      return "C:\\Feresa\\chrome-extension";
    },
    async settle() {
      calls.push(["settle"]);
      return { scroll: {}, owing: [] };
    },
    async address(...args) {
      calls.push(["address", ...args]);
      return args[1];
    },
    async use(...args) {
      calls.push(["use", ...args]);
      return { text: `Did ${args[1].tool}.\nPage ${args[0].slice(-4)}` };
    },
    async rest(...args) {
      calls.push(["rest", ...args]);
    },
    async picture(...args) {
      calls.push(["picture", ...args]);
    },
    async tools(...args) {
      calls.push(["tools", ...args]);
    },
    async tool(...args) {
      calls.push(["tool", ...args]);
      const [page, method, params] = args;
      return answers[method]?.(params, page) ?? {};
    },
    async screen(...args) {
      calls.push(["screen", ...args]);
    },
    async live(...args) {
      calls.push(["live", ...args]);
    },
    async liveSeen(...args) {
      calls.push(["liveSeen", ...args]);
    },
    async touch(...args) {
      calls.push(["touch", ...args]);
    },
    async webAddress(...args) {
      calls.push(["webAddress", ...args]);
      return args[0];
    },
    onLive: live.on,
    onLiveTold: liveTold.on,
    onLiveOver: (handler) => liveOver.on(() => handler()),
    onTool: tool.on,
    onState: state.on,
    onOpened: opened.on,
    onClosed: closed.on,
    onSoundLost: (handler) => soundLost.on(() => handler()),
    onKey: key.on,
    onPressed: (handler) => pressed.on(() => handler()),
    onAsk: ask.on,
    onAskGone: askGone.on,
    onDownload: download.on,
    onNotice: notice.on,
    onCopied: copied.on,
    onPicture: picture.on,
  };
}
