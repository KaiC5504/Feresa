import { type Accessor, batch, createEffect, createMemo, createSignal, on, onCleanup, untrack } from "solid-js";
import type { Connection } from "../client/connection";
import { onEvent } from "../client/watch";
import type { PhoneStatus } from "../protocol/PhoneStatus";
import { messageOf } from "../state/app";

export type PhoneStore = ReturnType<typeof createPhoneStore>;

/** Call inside a reactive root that outlives the page, so the page shows what is known at once. */
export function createPhoneStore(conn: Connection, here: Accessor<boolean> = () => true) {
  const [status, setStatus] = createSignal<PhoneStatus>();
  // Until this connection has said how things are, what is known is from the one before it.
  const [fresh, setFresh] = createSignal(false);
  const [lost, setLost] = createSignal(false);
  const [problem, setProblem] = createSignal<string>();
  const [codeProblem, setCodeProblem] = createSignal<string>();
  const [listed, setListed] = createSignal(false);
  const [opened, setOpened] = createSignal(false);
  const [adding, setAdding] = createSignal(false);
  const [joinedId, setJoinedId] = createSignal<string>();
  const [now, setNow] = createSignal(Date.now());
  let news = 0;
  let starting = false;
  // Asked for by hand, which counts as being there.
  let wanted = false;
  // Until the page was open here a code belongs to whoever asked for it.
  let seen = false;

  const pairing = createMemo(() => {
    const known = status();
    return opened() && known !== undefined && (adding() || known.phones.length === 0);
  });
  const code = createMemo(
    () => {
      const shown = status()?.code;
      return shown !== undefined && shown.expires_ms > now() ? shown : undefined;
    },
    undefined,
    { equals: (a, b) => a?.modules === b?.modules && a?.expires_ms === b?.expires_ms },
  );

  function apply(next: PhoneStatus) {
    const before = untrack(status);
    const paired =
      before === undefined || !untrack(pairing)
        ? undefined
        : next.phones.find((p) => !before.phones.some((old) => old.id === p.id && old.paired_ms === p.paired_ms));
    batch(() => {
      setNow(Date.now());
      setStatus(next);
      setFresh(untrack(conn.state) === "open");
      setProblem();
      if (paired === undefined) return;
      setJoinedId(paired.id);
      setAdding(false);
    });
  }

  async function load() {
    const heard = news;
    try {
      const next = await conn.request("phone.status", {});
      if (heard === news) apply(next);
    } catch (error) {
      setProblem(messageOf(error));
    }
  }

  async function startCode() {
    if (starting) return;
    starting = true;
    wanted = false;
    let next: PhoneStatus | undefined;
    try {
      next = await conn.request("phone.pair_start", {});
    } catch (error) {
      setCodeProblem(messageOf(error));
    }
    starting = false;
    if (next === undefined) return;
    // Without this a core that answers with no code would be asked again and again.
    if (next.code === undefined) setCodeProblem(next.problem ?? "Feresa could not make a code.");
    apply(next);
  }

  onEvent(conn, "phone.changed", (next) => {
    news += 1;
    apply(next);
  });

  createEffect(
    on([conn.state, () => opened() || listed()], ([state, shown]) => {
      if (state === "closed") setLost(true);
      if (state !== "open") return void setFresh(false);
      batch(() => {
        setLost(false);
        setProblem();
        setCodeProblem();
      });
      if (shown && !fresh()) void load();
    }),
  );

  // Keeps the core's code in step with the page: one while it belongs on screen, none otherwise. One that ends with
  // the owner away is not followed by another until they are back: a page left open would keep pairing possible, and
  // a code on screen holds updates back.
  createEffect(() => {
    if (!fresh()) return;
    if (!pairing() || code() !== undefined) wanted = false;
    if (pairing()) {
      if (code() === undefined && codeProblem() === undefined && (here() || wanted)) untrack(startCode);
    } else if (code() !== undefined && seen) {
      // One that could not be stopped ends by itself when its time is up.
      untrack(() => conn.request("phone.pair_stop", {}).then(apply, () => {}));
    }
  });

  // On the second as the code counts them, so it ends when it says.
  createEffect(() => {
    const shown = code();
    if (shown === undefined) return;
    let timer: ReturnType<typeof setTimeout>;
    const wait = () => {
      timer = setTimeout(
        () => {
          setNow(Date.now());
          wait();
        },
        (shown.expires_ms - Date.now()) % 1000 || 1000,
      );
    };
    wait();
    onCleanup(() => clearTimeout(timer));
  });

  const applied = async (asked: Promise<PhoneStatus>) => apply(await asked);

  return {
    /** What the core last said; kept while the core is away. */
    status,
    /**
     * The core is not answering, so what `status` says may be old and no code works. A window that starts shows
     * nothing about a core it may reach in a moment.
     */
    away: () => conn.state() !== "open" && (lost() || status() !== undefined),
    /** Why the core could not say which phones it has. */
    problem,
    /** A code belongs on screen: no phone is paired yet, or another is being added. */
    pairing,
    code,
    codeProblem,
    /** How long the code still works. */
    secondsLeft: () => Math.max(0, Math.ceil(((code()?.expires_ms ?? 0) - now()) / 1000)),
    /** The phone that was paired while its code was on screen. */
    joined: () => status()?.phones.find((p) => p.id === joinedId()),
    /** Something on screen names the paired phones, so the core is asked for them. */
    list: () => void setListed(true),
    /** The page is on screen; the core is asked for no code before. */
    open() {
      wanted = true;
      seen = true;
      setOpened(true);
    },
    close: () =>
      batch(() => {
        setOpened(false);
        setAdding(false);
        setJoinedId();
      }),
    addAnother() {
      wanted = true;
      batch(() => {
        setCodeProblem();
        setJoinedId();
        setAdding(true);
      });
    },
    cancelAdding: () => void setAdding(false),
    retry() {
      wanted = true;
      const reload = problem() !== undefined;
      batch(() => {
        setProblem();
        setCodeProblem();
      });
      if (reload) void load();
    },
    async remove(phone_id: string) {
      // With the last phone gone the page is for pairing again, which the core's news may say first.
      wanted = true;
      try {
        apply(await conn.request("phone.remove", { phone_id }));
      } finally {
        wanted = false;
      }
    },
    /** They wait on this PC until the app is open. */
    sendFiles: (phone_id: string, files: string[]) => applied(conn.request("phone.send_files", { phone_id, files })),
    stopFiles: (phone_id: string) => applied(conn.request("phone.stop_files", { phone_id })),
    setPushKey: (path: string, key_id?: string) =>
      applied(conn.request("phone.set_push_key", key_id === undefined ? { path } : { path, key_id })),
    testPush: () => conn.request("phone.test_push", {}),
  };
}
