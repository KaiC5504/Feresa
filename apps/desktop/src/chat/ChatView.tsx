import { createEffect, createMemo, createSignal, For, type JSX, on, onCleanup, onMount, Show, untrack } from "solid-js";
import { ConnectionContext, useConnection } from "../client/connection";
import { useIsHere, useMoves } from "../devices/context";
import { DeviceStrip } from "../devices/DeviceStrip";
import { MovedBar } from "../devices/MovedBar";
import { OffBar } from "../devices/OffBar";
import { LandingBar } from "../landing/LandingBar";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";
import { AgentView } from "./AgentView";
import "./ChatView.css";
import { Composer, chatDraftKey } from "./Composer";
import { ChatIcon } from "./icons";
import { ChatFolderContext } from "./linksContext";
import { type GoTo, MessageList } from "./MessageList";
import { Meters } from "./Meters";
import { firstToSend, sendQueuedNow } from "./Queue";
import { cancelEdit, editDraftKey, editIn, holdEdit, overtaken, type QueueEdit, saveEdit } from "./queueEdit";
import { QuestionCard } from "./QuestionCard";
import { questionState } from "./questionState";
import { RewoundStrip } from "./Rewind";
import type { RateLimit } from "../protocol/RateLimit";
import type { ThreadStatus } from "../protocol/ThreadStatus";
import { listen } from "../ui/listen";
import { createThreadStore, type ThreadStore } from "./threadStore";
import { WaitingBanner } from "./WaitingBanner";
import { createWaitingCards } from "./waitingCards";

/** Longest the chat in view is kept while the next one opens; a slower open shows its loading state. */
const HOLD_MS = 250;

type Place = "shown" | "coming" | "going";

type ChatProps = {
  threadId: string;
  /** The item of an agent of this chat, whose work shows in the chat's place. */
  agent?: string;
  workdir?: string;
  /** The project's name and the session's branch, for the line under the message box. */
  project?: string;
  branch?: string;
  /** It belongs to no project. */
  loose?: boolean;
  /** A card of the chat to bring into view, anew with each object. */
  goTo?: GoTo;
  /** The chat's status as the session list last saw it, so Send or Stop is right from the first frame. */
  status?: ThreadStatus;
  /** The account's usage windows as last reported by any chat, since they are not per chat. */
  limits?: RateLimit[];
  onStore?(store: ThreadStore): () => void;
  /** The store of a chat the window holds itself, such as one the core is still making. */
  storeOf?(threadId: string): ThreadStore | undefined;
  /** Forks the chat from one of its replies; without it no reply offers that. */
  onFork?(threadId: string, itemId: string, newSession: boolean): Promise<void>;
  /** Shows an agent of the chat in a tab of its own. */
  onOpenAgent?(threadId: string, itemId: string, name: string): void;
  /** Puts the chat itself in front again, from one of its agents. */
  onOpenChat?(threadId: string): void;
};

/**
 * `onStore` hands the store of the chat in view out (for the right panel) and returns what to do when it goes.
 * `workdir` is the session's folder: the chat's steps show their paths from it.
 *
 * On a switch the chat in view stays until the next one has its items, laid out at its end, and the
 * two swap on one frame: a skeleton or a half-placed list between them read as a flicker. The next
 * chat's message box is in front from the start.
 */
export function ChatView(props: ChatProps): JSX.Element {
  let root!: HTMLDivElement;
  const [shown, setShown] = createSignal(untrack(() => props.threadId));
  const [coming, setComing] = createSignal<string>();
  createEffect(
    on(
      () => props.threadId,
      (id) => setComing(id === shown() ? undefined : id),
      { defer: true },
    ),
  );
  // Typing in the message box when the chat is swapped goes on in the next chat's box.
  let typing = false;
  function arrived(threadId: string) {
    if (coming() !== threadId) return;
    setShown(threadId);
    setComing(undefined);
    // Once the swap is on the page: the box cannot take focus while its chat is still hidden.
    if (typing) queueMicrotask(() => root.querySelector<HTMLTextAreaElement>(".composer-input")?.focus());
    typing = false;
  }
  createEffect(() => {
    const next = coming();
    if (next === undefined) return;
    const timer = setTimeout(() => arrived(next), HOLD_MS);
    onCleanup(() => clearTimeout(timer));
  });
  // The one coming goes first, so the document's first chat is always the one asked for.
  const views = createMemo(() => [coming(), shown()].filter((id) => id !== undefined));
  const placeOf = (threadId: string): Place =>
    threadId === coming() ? "coming" : coming() === undefined ? "shown" : "going";
  return (
    <div class="chat-views" ref={root}>
      <For each={views()}>
        {(threadId) => (
          <Reached threadId={threadId}>
            <OneChat
              {...props}
              threadId={threadId}
              asked={props.threadId === threadId}
              place={placeOf(threadId)}
              onReady={() => arrived(threadId)}
              onLeftTyping={() => (typing = true)}
            />
          </Reached>
        )}
      </For>
    </div>
  );
}

/** What is inside talks to the core that has the chat, and is made anew when another one has it. */
function Reached(props: { threadId: string; children: JSX.Element }): JSX.Element {
  const here = useConnection();
  const moves = useMoves();
  return (
    <Show when={moves.afar(props.threadId)?.id ?? "here"} keyed>
      {(id) => (
        <ConnectionContext.Provider value={moves.connectionTo(id) ?? here}>{props.children}</ConnectionContext.Provider>
      )}
    </Show>
  );
}

/** One thing the line under the message box tells of the chat. */
function Told(props: { title?: string; icon: JSX.Element; name: string }) {
  return (
    <span class="composer-quiet" title={props.title}>
      {props.icon}
      <span>{props.name}</span>
    </span>
  );
}

function OneChat(
  props: ChatProps & {
    /** Whether this is the chat asked for; once another is, it keeps the folder and the agent it had. */
    asked: boolean;
    place: Place;
    onReady(): void;
    /** Called when this chat starts going while its message box has focus. */
    onLeftTyping(): void;
  },
): JSX.Element {
  const conn = useConnection();
  const moves = useMoves();
  const away = () => {
    const place = moves.placeOf(props.threadId);
    return place?.type === "moved" ? place : undefined;
  };
  const locked = () => {
    const place = moves.placeOf(props.threadId);
    return place?.type === "moving" ? `Moving to ${place.device}` : undefined;
  };
  const afar = () => moves.afar(props.threadId);
  const workdir = createMemo<string | undefined>(
    (had) => (props.asked ? props.workdir : had),
    untrack(() => props.workdir),
  );
  const store = props.storeOf?.(props.threadId) ?? createThreadStore(conn, props.threadId, workdir, props.status);
  onCleanup(store.dispose);
  const agent = createMemo<string | undefined>(
    (had) => (props.asked ? props.agent : had),
    untrack(() => props.agent),
  );
  /** Whether an agent has the chat's place; a chat that could not be opened says so itself. */
  const behind = () => agent() !== undefined && store.phase() !== "failed";
  // The panel keeps the chat on screen's cards, so they change on the frame the chat does.
  const onScreen = createMemo(() => props.place !== "coming");
  createEffect(() => {
    if (!onScreen()) return;
    const release = props.onStore?.(store);
    onCleanup(() => release?.());
  });
  createEffect(() => {
    if (store.phase() !== "loading") props.onReady();
  });
  let view!: HTMLElement;
  let dock!: HTMLDivElement;
  // The list leaves room under its last item for the composer floating over it.
  const observer = new ResizeObserver(() => view.style.setProperty("--dock-h", `${dock.offsetHeight}px`));
  // Set before the first paint: the observer reports only after it, which left one frame at the default.
  onMount(() => {
    view.style.setProperty("--dock-h", `${dock.offsetHeight}px`);
    observer.observe(dock);
  });
  onCleanup(() => observer.disconnect());
  // The chat being left takes no focus or clicks and leaves the accessibility tree for its last frames.
  createEffect(() => {
    const going = props.place === "going";
    if (going && document.activeElement?.matches(".composer-input") && view.contains(document.activeElement))
      props.onLeftTyping();
    view.toggleAttribute("inert", going);
  });
  const [sends, setSends] = createSignal(0);
  const here = useIsHere(store);
  const [below, setBelow] = createSignal<string[]>([]);
  const waitingCards = createWaitingCards(
    store,
    conn,
    (threadId) => moves.placeOf(threadId) !== undefined,
    () => agent() !== undefined,
    below,
  );
  const [goTo, setGoTo] = createSignal<GoTo>();
  async function goToCard(itemId: string) {
    try {
      if (!(await store.reach(itemId))) return;
      const parent = store.item(itemId)().parent_id;
      // What an agent of the chat made shows in the agent's own tab.
      if (parent !== undefined) {
        if (!(await store.reach(parent))) return;
        const by = store.item(parent)().body;
        props.onOpenAgent?.(props.threadId, parent, by.type === "subagent" ? by.label : "");
      } else if (agent() !== undefined) props.onOpenChat?.(props.threadId);
      setGoTo({ itemId });
    } catch {
      // The connection went while older messages loaded, which its own banner says.
    }
  }
  createEffect(on(() => props.goTo, (to) => to && props.asked && void goToCard(to.itemId), { defer: true }));
  createEffect(on(agent, (id) => id === undefined && setGoTo(undefined), { defer: true }));
  const ready = () => store.phase() === "ready";
  const asked = createMemo(() =>
    ready() && here() ? store.questions().find((id) => !questionState(store, id).sent[0]()) : undefined,
  );
  createEffect(
    on(asked, (id) => {
      // A message being written or changed stays in front, with the question folded above it.
      const box = document.activeElement;
      const writing = box instanceof HTMLTextAreaElement && view.contains(box) && box.value !== "";
      if (id !== undefined && (writing || edit() !== undefined)) questionState(store, id).folded[1](true);
    }),
  );
  const boxHidden = () => {
    const id = asked();
    return id !== undefined && !questionState(store, id).folded[0]();
  };

  const edit = createMemo(() => (away() === undefined ? editIn(props.threadId) : undefined));
  const hold = () => {
    const open = edit();
    if (open !== undefined) holdEdit(store, props.threadId, open);
  };
  // The core lets go of a held message when the connection drops.
  onMount(hold);
  createEffect(on(conn.state, (now) => now === "open" && hold(), { defer: true }));
  createEffect(() => {
    const open = edit();
    if (open !== undefined && ready() && !store.queued().includes(open.itemId)) void overtaken(props.threadId, open);
  });
  createEffect(
    on(
      () => boxHidden() || edit(),
      (now, before) => {
        // What had the keyboard went with the card or the edit.
        if (now || !before || props.place !== "shown") return;
        queueMicrotask(() => {
          if (document.activeElement === document.body)
            view.querySelector<HTMLElement>(".composer-input")?.focus({ preventScroll: true });
        });
      },
      { defer: true },
    ),
  );

  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key !== "Enter" || !event.ctrlKey || !event.shiftKey || event.altKey || event.metaKey) return;
    if (props.place !== "shown" || behind() || view.checkVisibility?.() === false) return;
    const next = firstToSend(store);
    if (next === undefined) return;
    event.preventDefault();
    if (!event.repeat && here() && store.status() !== "failed" && edit()?.itemId !== next) sendQueuedNow(store, next);
  };
  listen(document, "keydown", onKeyDown, true);

  const Where = () => (
    <>
      <Show when={afar()}>
        {(device) => (
          <>
            <Told title="Runs on this device" icon={<Icon name={device().kind} />} name={device().name} />
            <span class="composer-where-sep" />
          </>
        )}
      </Show>
      <Show when={props.project}>
        {(name) => <Told title={workdir()} icon={<ChatIcon name="folder" />} name={name()} />}
      </Show>
      <Show when={props.loose}>
        <Told title={workdir()} icon={<Icon name="telescope" />} name="No project" />
      </Show>
      <Show when={props.project && props.branch}>
        <span class="composer-where-sep" />
      </Show>
      <Show when={props.branch}>
        {(branch) => <Told title="Branch" icon={<ChatIcon name="branch" />} name={branch()} />}
      </Show>
    </>
  );
  const Box = ({ open }: { open?: QueueEdit }) => (
    <Composer
      store={store}
      draftKey={open === undefined ? chatDraftKey(props.threadId) : editDraftKey(props.threadId, open.itemId)}
      locked={locked()}
      afar={afar()?.name}
      onSent={() => {
        if (open !== undefined) return;
        setSends((n) => n + 1);
        moves.wroteIn(props.threadId);
      }}
      edit={
        open && {
          mentions: open.mentions,
          onSave: (message, shown) => saveEdit(store, props.threadId, open, message, shown),
          onCancel: () => cancelEdit(store, props.threadId, open),
        }
      }
      where={<Where />}
      meters={<Meters store={store} limits={props.limits} />}
    />
  );
  return (
    <section
      class="chat-view fills"
      classList={{ "chat-coming": props.place === "coming", "chat-going": props.place === "going", "chat-behind": behind() }}
      ref={view}
      aria-label="Chat"
      data-asking={boxHidden() ? "" : undefined}
      data-drop-zone
    >
      <Show
        when={store.phase() !== "failed"}
        fallback={
          <div class="chat-failed in-stack">
            <p>This chat could not be opened.</p>
            <Button onClick={() => void store.reopen()}>Try again</Button>
          </div>
        }
      >
        <ChatFolderContext.Provider value={workdir}>
          <WaitingBanner cards={here() ? waitingCards() : []} onGoTo={(itemId) => void goToCard(itemId)} />
          <div class="chat-list">
            <MessageList
              store={store}
              threadId={props.threadId}
              asked={asked()}
              move={moves.moveIn(props.threadId)}
              onTryMoveAgain={() => moves.tryAgain(props.threadId)}
              onUseHere={() => moves.useHere(props.threadId)}
              onFork={props.onFork && ((itemId, newSession) => props.onFork!(props.threadId, itemId, newSession))}
              sends={sends()}
              goTo={goTo()}
              onAsksBelow={setBelow}
            />
          </div>
          <Show when={agent()} keyed>
            {(id) => <AgentView store={store} id={id} goTo={goTo()} />}
          </Show>
        </ChatFolderContext.Provider>
      </Show>
      <div class="chat-dock" ref={dock}>
        <Show
          when={away()}
          fallback={
            <>
              <Show when={asked()} keyed>
                {(id) => <QuestionCard store={store} id={id} />}
              </Show>
              <LandingBar session={store.thread()?.session_id} thread={props.threadId} />
              <DeviceStrip session={store.thread()?.session_id} />
              <Show when={afar()?.away} keyed>
                {(why) => <OffBar why={why} kind={afar()?.kind ?? "desktop"} where={<Where />} />}
              </Show>
              <Show when={edit() === undefined && !boxHidden() && afar()?.away === undefined}>
                <RewoundStrip store={store} threadId={props.threadId} />
              </Show>
              <div hidden={boxHidden() || afar()?.away !== undefined}>
                <Show when={edit()} keyed fallback={<Box />}>
                  {(open) => <Box open={open} />}
                </Show>
              </div>
            </>
          }
        >
          {(place) => (
            <>
              <LandingBar session={store.thread()?.session_id} thread={props.threadId} />
              <DeviceStrip session={store.thread()?.session_id} />
              <MovedBar
                device={place().device}
                kind={moves.kindOf(place().device_id)}
                at={moves.movedAt(props.threadId)}
                where={<Where />}
                onUseHere={() => moves.useHere(props.threadId)}
              />
            </>
          )}
        </Show>
      </div>
    </section>
  );
}
