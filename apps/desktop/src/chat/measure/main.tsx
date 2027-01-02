import { createSignal } from "solid-js";
import { render } from "solid-js/web";
import { ConnectionContext } from "../../client/connection";
import { createFakeConnection } from "../../client/fake";
import { answeredThread, CHAT_THREAD_ID, chatFixtures, chatSnapshot, heldThread } from "../../dev/chatFixtures";
import type { ThreadEvent } from "../../protocol/ThreadEvent";
import type { ThreadMeta } from "../../protocol/ThreadMeta";
import "../../styles/fonts.css";
import "../../styles/tokens.css";
import "../../styles/base.css";
import { loadFonts } from "../../styles/loadFonts";
import baseCss from "../../styles/base.css?inline";
import { ChatView } from "../ChatView";
import { PresenceContext } from "../news";
import "./measure.css";

// The app's build puts every stylesheet on every page, so a class name another part uses shows here too.
import.meta.glob(["../../**/*.css", "!./**"], { eager: true });
// In the app's bundle base.css comes after the chat's styles, so its rules win ties; the same here.
document.head.append(Object.assign(document.createElement("style"), { textContent: baseCss }));

// The chat alone in the island's place, for tests/measure/chat.spec.ts: the long fixture thread, or
// with ?thread=tall a short one of very tall replies, or with ?thread=new one message with several
// answers, all but the first new, or that one too with &read=none, and &before=n short turns ahead of it, or with ?thread=held a held command in each state. With ?mount=manual it waits for chat.mount().
// The Latin Geist faces load first, as the app's src/main.tsx does before its first render.
const query = new URLSearchParams(location.search);
const seed = chatFixtures({ tall: query.get("thread") === "tall" });
if (query.get("thread") === "new") {
  const { items, read: first } = answeredThread(Number(query.get("before") ?? 0));
  const read = query.get("read") === "none" ? { to_ms: 0 } : first;
  const snapshot = seed.snapshots[CHAT_THREAD_ID]!;
  seed.snapshots[CHAT_THREAD_ID] = {
    ...snapshot,
    items,
    total_items: items.length,
    first_index: 0,
    thread: { ...snapshot.thread, status: "idle", read },
  };
}
if (query.get("thread") === "held") seed.snapshots[CHAT_THREAD_ID] = chatSnapshot(heldThread());
const [present, setPresent] = createSignal(true, { equals: false });
const lastId = seed.snapshots[CHAT_THREAD_ID]!.items.at(-1)!.id;
const conn = createFakeConnection(seed);
let seq = 0;

declare global {
  interface Window {
    chat: {
      emit(event: ThreadEvent): void;
      /** The chat's meta as its snapshot has it, for a check to change one field of. */
      meta: ThreadMeta;
      /** Settles once the fonts the app loads before its first render are in. */
      fontsLoaded: Promise<unknown>;
      /** The owner writes back. */
      write(): Promise<unknown>;
      /** The owner leaves the chat, or comes back to it. */
      present(here: boolean): void;
      /** Shows the chat and resolves with the milliseconds until its last item has been painted. */
      mount(): Promise<number>;
    };
  }
}

function show() {
  render(
    () => (
      <ConnectionContext.Provider value={conn}>
        <div class="measure-frame">
          <div class="measure-island">
            <PresenceContext.Provider value={present}>
              <ChatView threadId={CHAT_THREAD_ID} />
            </PresenceContext.Provider>
          </div>
        </div>
      </ConnectionContext.Provider>
    ),
    document.getElementById("root")!,
  );
}

/** Resolves when the first frame in which `ready()` holds has been handed on for painting. */
function paintedWhen(ready: () => boolean): Promise<number> {
  return new Promise((resolve) => {
    const frame = () => {
      if (!ready()) return requestAnimationFrame(frame);
      const channel = new MessageChannel();
      channel.port1.onmessage = () => resolve(performance.now());
      channel.port2.postMessage(0);
    };
    requestAnimationFrame(frame);
  });
}

function lastItemInView() {
  const row = document.querySelector(`[data-item-id="${lastId}"]`);
  const scroller = document.querySelector(".chat-scroll");
  if (row === null || scroller === null) return false;
  const a = row.getBoundingClientRect();
  const b = scroller.getBoundingClientRect();
  return a.bottom > b.top && a.top < b.bottom;
}

window.chat = {
  emit: (event) => conn.emit("thread.event", { thread_id: CHAT_THREAD_ID, seq: ++seq, event }),
  meta: seed.snapshots[CHAT_THREAD_ID]!.meta,
  fontsLoaded: loadFonts(),
  write: () => conn.request("thread.send", { thread_id: CHAT_THREAD_ID, text: "Thanks", images: [], mentions: [] }),
  present: setPresent,
  mount: () => {
    const start = performance.now();
    show();
    return paintedWhen(lastItemInView).then((end) => end - start);
  },
};

if (query.get("mount") !== "manual") void window.chat.fontsLoaded.then(show);
