import { createSignal } from "solid-js";
import type { Connection } from "../client/connection";
import { onEvent } from "../client/watch";
import { isLocal } from "../github/links";
import type { GithubLink } from "../protocol/GithubLink";
import type { MakingStep } from "../protocol/MakingStep";
import { withEntry } from "./collections";

function stepWords(step: MakingStep): string {
  switch (step.type) {
    case "fetching":
      return "Getting the newest code";
    case "adding":
      return "Making the worktree";
    case "copying":
      return `Copying ${step.files.toLocaleString("en-US")} ${step.files === 1 ? "file" : "files"}`;
  }
}

const keyOf = (projectId: string, from?: GithubLink) =>
  [projectId, ...(from === undefined ? [] : [from.kind, from.number, isLocal(from)])].join(" ");

/** What the core is at with the sessions this window has it make, by the project and what each starts from. */
export function createMaking(conn: Connection) {
  const [steps, setSteps] = createSignal<ReadonlyMap<string, MakingStep>>(new Map());
  // Two chats started without an issue in one project cannot be told apart, so they share a key.
  const asked = new Map<string, number>();
  const waiting = new Map<string, () => void>();

  onEvent(conn, "session.making", ({ project_id, from, step }) => {
    const key = keyOf(project_id, from);
    if (!asked.has(key)) return;
    setSteps((now) => withEntry(now, key, step));
    if (step.type !== "fetching") waiting.get(key)?.();
  });

  return {
    words(projectId: string, from?: GithubLink): string | undefined {
      const step = steps().get(keyOf(projectId, from));
      return step && stepWords(step);
    },
    begun(projectId: string, from?: GithubLink) {
      const key = keyOf(projectId, from);
      asked.set(key, (asked.get(key) ?? 0) + 1);
    },
    /** Resolves once the newest code is there for this one, and so for the next. */
    fetched: (projectId: string, from?: GithubLink) =>
      new Promise<void>((resolve) => waiting.set(keyOf(projectId, from), resolve)),
    ended(projectId: string, from?: GithubLink) {
      const key = keyOf(projectId, from);
      const others = (asked.get(key) ?? 1) - 1;
      if (others > 0) return void asked.set(key, others);
      asked.delete(key);
      waiting.delete(key);
      setSteps((now) => withEntry(now, key, undefined));
    },
  };
}
