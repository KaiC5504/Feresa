import { createEffect, createRoot } from "solid-js";
import type { Connection } from "../client/connection";
import { onEvent } from "../client/watch";
import { count } from "../flows/losses";
import type { GithubLink } from "../protocol/GithubLink";
import type { MissingProject } from "../protocol/MissingProject";
import type { OwnWork } from "../protocol/OwnWork";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import type { Hub } from "./hub";

/** What a new session on another device starts from: GitHub's newest, or the copy of one of the two. */
export type Source = "github" | "there" | "here";

/** Where a new session goes when that is not this device. */
export type StartOn = {
  id: string;
  name: string;
  source: Source;
  /** The session is made here and moves there, with the project to `folder` when it is not there yet. */
  send?: { folder?: string };
};

/** What both devices have of a project, before a session of it starts on the other one. */
export type Look = {
  git: boolean;
  here?: OwnWork;
  there?: OwnWork;
  /** The project is not on the other device. */
  absent: boolean;
  missing?: MissingProject;
  problem?: string;
};

const some = (n: number, what: string) => (n === 0 ? [] : [count(n, what)]);

/** What there is to start from; the first is picked until the owner picks, and one alone is no question. */
export function sourcesFor(
  look: Look,
  start: { device: string; worktree: boolean; linked: boolean },
): { id: Source; label: string }[] {
  const github = { id: "github" as const, label: "GitHub’s newest" };
  if (start.linked) return [github];
  const { here, there } = look;
  const changed = [...some(here?.commits ?? 0, "commit"), ...some(here?.files ?? 0, "changed file")];
  const mine = { id: "here" as const, label: changed.length === 0 ? "This PC’s copy" : `This PC: ${changed.join(", ")}` };
  const own = look.git && here !== undefined && (changed.length > 0 || !here.has_remote) ? [mine] : [];
  if (look.absent) {
    const fetched = look.git && start.worktree && here?.has_remote !== false;
    return fetched ? [github, ...own] : [mine];
  }
  if (!look.git || !start.worktree) return [{ id: "there", label: `${start.device}’s folder` }, ...own];
  const commits = some(there?.commits ?? 0, "commit");
  const theirs = {
    id: "there" as const,
    label: commits.length === 0 ? `${start.device}’s copy` : `${start.device}: ${commits.join("")}`,
  };
  if (there?.has_remote === false) return [theirs, ...own];
  return [github, ...own, ...(commits.length > 0 ? [theirs] : [])];
}

/** Compares the project here with the one on the device. Rejects when one of them does not answer. */
export async function lookAtBoth(hub: Hub, local: Connection, project: Project, deviceId: string): Promise<Look> {
  const there = hub.connectionTo(deviceId);
  if (there === undefined) throw new Error("That device is not paired.");
  const onlyThere = hub.onlyOn(project.id) !== undefined;
  const absent = hub.projectOn(deviceId, project.id) === undefined;
  const work = (conn: Connection) => conn.request("project.own_work", { project_id: project.id });
  const [mine, theirs, check] = await Promise.all([
    project.is_git && !onlyThere ? work(local) : undefined,
    project.is_git && !absent ? work(there) : undefined,
    absent ? local.request("device.check_project", { project_id: project.id, device_id: deviceId }) : undefined,
  ]);
  return { git: project.is_git, here: mine, there: theirs, absent, missing: check?.missing_project, problem: check?.problem };
}

/** Resolves once the device has the session, and rejects with why when its move there ends otherwise. */
function onceThere(hub: Hub, local: Connection, sessionId: string, deviceId: string) {
  let stop!: () => void;
  const there = new Promise<void>((resolve, reject) =>
    createRoot((dispose) => {
      stop = dispose;
      createEffect(() => {
        if (hub.deviceOf(sessionId)?.id === deviceId) resolve();
        // It has the session, and nothing tells when it is back.
        else if (hub.movedTo(sessionId) === deviceId && hub.device(deviceId)?.away !== undefined)
          reject(new Error(`${hub.device(deviceId)!.away} before the session could start.`));
        else return;
        queueMicrotask(dispose);
      });
      onEvent(local, "move.changed", ({ session_id, phase }) => {
        if (session_id !== sessionId || (phase.type !== "failed" && phase.type !== "cancelled")) return;
        reject(new Error(phase.type === "failed" ? phase.why : "The move was cancelled."));
        queueMicrotask(dispose);
      });
    }),
  );
  // Nobody waits any more when the move itself is refused.
  there.catch(() => {});
  return { there, stop };
}

/** Takes away what is left here of a session that was made only to move: it never had a chat, and all of it is there. */
function clearHere(local: Connection, sessionId: string) {
  const clear = () =>
    local.request("session.delete", { session_id: sessionId, delete_branch: true }).then(
      () => off(),
      // Refused until the move is over on this side too.
      () => {},
    );
  const off = local.on("move.changed", ({ session_id, phase }) => {
    if (session_id === sessionId && phase.type === "done") void clear();
  });
  void clear();
}

/** Makes a session on another device, and answers once it is there. */
export async function makeOn(
  hub: Hub,
  local: Connection,
  projectId: string,
  on: StartOn,
  worktree: boolean,
  from?: GithubLink,
): Promise<{ session: Session; conn: Connection }> {
  const conn = hub.connectionTo(on.id);
  if (conn === undefined) throw new Error(`${on.name} is not paired.`);
  const linked = from === undefined ? {} : { from };
  if (on.send === undefined) {
    const session =
      on.source === "there" && worktree
        ? await conn.request("session.create_from_own", { project_id: projectId })
        : await conn.request("session.create", { project_id: projectId, worktree, ...linked });
    await onceThere(hub, local, session.id, on.id).there;
    return { session, conn };
  }

  // In the project's own folder a session takes the uncommitted work along.
  const session = await local.request("session.create", {
    project_id: projectId,
    worktree: on.source === "github",
    ...linked,
  });
  const { there, stop } = onceThere(hub, local, session.id, on.id);
  try {
    const { running } = await local.request("session.move_check", { session_id: session.id, device_id: on.id });
    if (running.length > 0) {
      const names = running.map((it) => `“${it.name}”`).join(", ");
      throw new Error(`${names} still works in this folder. Send again once that is done, or start from GitHub’s newest.`);
    }
    const { folder } = on.send;
    await local.request("session.move", {
      session_id: session.id,
      device_id: on.id,
      ...(folder === undefined ? {} : { project_folder: folder }),
    });
    await there;
  } catch (error) {
    stop();
    await local.request("session.delete", { session_id: session.id, delete_branch: true }).catch(() => {});
    throw error;
  }
  clearHere(local, session.id);
  return { session, conn };
}
