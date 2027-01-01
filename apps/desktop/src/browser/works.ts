import { createEffect, createSignal, on, onCleanup } from "solid-js";
import type { Connection } from "../client/connection";
import type { Attempt } from "../flows/Notice";
import type { PageAnswer } from "../protocol/PageAnswer";
import type { Thread } from "../protocol/Thread";
import { carry } from "../shell/carry";
import { type AppState, messageOf } from "../state/app";

/** A page, a simulator or a screen a chat's Claude uses, from its first use until its turn ends. */
export type ClaudeWork = {
  /** The page's id, the simulator's or the device's. */
  place: string;
  thread: string;
  session: string;
  /** What it does, or did last. */
  what: string;
  /** The owner has it, until they give it back. */
  taken: boolean;
  /** The turn that used it has ended. Only one that is still taken stays on. */
  over: boolean;
};

/** Something a chat's Claude asked for and has no answer to yet. */
export type Ask = { thread: string; place?: string; begun: boolean; refused?: string; refuse(why: string): void };

type Words = {
  /** The owner took it over. */
  taken: string;
  /** It took too long. */
  late: string;
  /** What to do before asking for the same again. */
  again: string;
  /** What the owner's card says while it is theirs, and once Claude has it back. */
  yours: string;
  back: string;
};

/** For anything Claude sees as a picture. */
export const wordsFor = (what: string): Words => ({
  taken: `The owner took the ${what} over.`,
  late: `The ${what} took too long.`,
  again: `What you asked for may have been done: look at the ${what} before you do it again.`,
  yours: `You have this ${what}`,
  back: `Has the ${what} back`,
});

const STOPPED = "The owner stopped this.";
const NOT_DONE = "Nothing was done on it.";
const GO_ON = "Go on with something else, or end your turn and say what you wait for.";
/** Before the core gives up on an answer, which would leave what waits here to go on by itself. */
const ANSWERS_WITHIN = 45_000;

/** A command it waits for after its turn uses no place; an agent may. */
export const isWorking = ({ status, background_agents, background_commands }: Thread) =>
  (status !== "idle" && status !== "failed") || (background_agents ?? 0) > (background_commands ?? 0);

/**
 * What the chats' Claudes do in one kind of place, `kind`, with the owner's Take over and Stop. `rest` is called with a
 * place Claude lets go of. Call inside a reactive root.
 */
export function createWorks(kind: string, conn: Connection, attempt: Attempt, words: Words, rest: (place: string) => void) {
  const kept = carry(`works in ${kind}`, (): ClaudeWork[] => works()) ?? [];
  /** The one used last comes last. */
  const [works, setWorks] = createSignal(kept);
  /** One thing at a time in each. */
  const queues = new Map<string, Promise<unknown>>();
  const asks = new Set<Ask>();

  const workIn = (place: string) => works().find((work) => work.place === place);
  const change = (place: string, to: Partial<ClaudeWork>) =>
    setWorks((all) => all.map((work) => (work.place === place ? { ...work, ...to } : work)));

  /** Calls off what is asked for, also what waits its turn. */
  function refuse(which: (ask: Ask) => boolean, why: string) {
    for (const ask of [...asks]) if (which(ask)) ask.refuse(why);
  }

  /** The turns of these chats have ended. */
  function end(ended: (thread: string) => boolean) {
    refuse(({ thread }) => ended(thread), STOPPED);
    for (const { place, thread } of works()) if (ended(thread)) rest(place);
    setWorks((all) => all.flatMap((work) => (!ended(work.thread) ? [work] : work.taken ? [{ ...work, over: true }] : [])));
  }

  function goOn(ask: Ask) {
    if (ask.refused !== undefined) throw new Error(ask.refused);
    if (ask.place !== undefined && workIn(ask.place)?.taken) throw new Error(`${words.taken} ${NOT_DONE} ${GO_ON}`);
  }

  function answer(thread: string, run: (ask: Ask) => Promise<PageAnswer>): Promise<PageAnswer> {
    return new Promise((resolve, reject) => {
      const ask: Ask = {
        thread,
        begun: false,
        refuse(why) {
          ask.refused = `${why} ${ask.begun ? words.again : NOT_DONE}${why === words.taken ? ` ${GO_ON}` : ""}`;
          asks.delete(ask);
          reject(new Error(ask.refused));
        },
      };
      asks.add(ask);
      const late = setTimeout(() => {
        ask.refuse(words.late);
        if (ask.begun) rest(ask.place!);
      }, ANSWERS_WITHIN);
      void run(ask)
        .then(resolve, reject)
        .finally(() => {
          clearTimeout(late);
          asks.delete(ask);
        });
    });
  }

  /** Whose turns ended while an update changed the interface. */
  async function endKept() {
    for (const id of new Set(kept.map(({ thread }) => thread))) {
      const works = await conn.request("thread.get", { thread_id: id }).then(isWorking, () => false);
      if (!works) end((thread) => thread === id);
    }
  }
  let hasOpened = false;
  createEffect(
    on(conn.state, (now) => {
      // Whose turns ended meanwhile is not known.
      if (now !== "open") return void (hasOpened && end(() => true));
      if (!hasOpened) void endKept();
      hasOpened = true;
    }),
  );
  onCleanup(
    conn.on("thread.changed", (thread) => {
      if (!isWorking(thread)) end((id) => id === thread.id);
    }),
  );

  return {
    works,
    workIn,
    change,
    goOn,
    use(place: string, thread: string, session: string, what: string) {
      const work = { place, thread, session, what, taken: false, over: false };
      setWorks((all) => [...all.filter((other) => other.place !== place), work]);
    },
    /** What Claude does in the place that a session shows, itself or by this command. */
    atWork(place: string | undefined, session: string, command?: { thread: string; what: string }): { work: ClaudeWork; command: boolean } | undefined {
      const work = place === undefined ? undefined : workIn(place);
      if (work !== undefined) return { work, command: false };
      if (place === undefined || command === undefined) return undefined;
      return { command: true, work: { place, thread: command.thread, session, what: command.what, taken: false, over: false } };
    },
    /** Drops those that are gone, from when the sessions are known. Call inside a reactive root. */
    dropWhen(state: AppState, gone: (work: ClaudeWork) => boolean) {
      createEffect(() => {
        if (state.lists().state === "ready" && works().some(gone)) setWorks((all) => all.filter((work) => !gone(work)));
      });
    },
    /** `act` in the place once what came before is done, unless it is called off meanwhile. */
    inTurn(place: string, ask: Ask, act: () => Promise<PageAnswer>): Promise<PageAnswer> {
      const before = queues.get(place) ?? Promise.resolve();
      const done = before.then(() => {
        goOn(ask);
        return act();
      });
      queues.set(place, done.catch(() => {}));
      return done;
    },
    /** Does what was asked for and answers the core. */
    reply(asked: { id: number; thread_id: string }, run: (ask: Ask) => Promise<PageAnswer>) {
      void answer(asked.thread_id, run)
        .catch((error: unknown): PageAnswer => ({ text: messageOf(error), failed: true }))
        .then((answer) => conn.request("browser.answer", { id: asked.id, answer }))
        // The core gave up on it, and has told Claude so.
        .catch(() => {});
    },
    forOwner: {
      /** Something is asked for that has no answer yet. */
      busy: () => asks.size > 0,
      takeOver(place: string) {
        change(place, { taken: true, what: words.yours });
        refuse((ask) => ask.place === place, words.taken);
        rest(place);
      },
      giveBack(place: string) {
        if (workIn(place)?.over) setWorks((all) => all.filter((work) => work.place !== place));
        else change(place, { taken: false, what: words.back });
      },
      /** The chat's own Stop. */
      stop({ thread }: Pick<ClaudeWork, "thread">) {
        refuse((ask) => ask.thread === thread, STOPPED);
        for (const work of works()) if (work.thread === thread) rest(work.place);
        void attempt("The chat did not stop.", async () => {
          await conn.request("thread.stop", { thread_id: thread });
        });
      },
    },
  };
}

export type ClaudeWorks = ReturnType<typeof createWorks>;
