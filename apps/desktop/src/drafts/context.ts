import { type Context, createContext, useContext } from "solid-js";
import { openLink } from "../chat/links";
import type { GithubLink } from "../protocol/GithubLink";
import type { Session } from "../protocol/Session";
import type { StartFailure } from "../state/app";

export type DraftsEnv = {
  /** The project's repository as `owner/repo`, when it has a GitHub remote. */
  repoOf(projectId: string): string | undefined;
  /** Whether the project is known to have no GitHub remote, so Feresa keeps its issues itself. */
  keepsIssues?(projectId: string): boolean;
  /** The other device the project is only on. */
  onlyOn?(projectId: string): { id: string; name: string } | undefined;
  /** Shows an issue or pull request; the app opens it on its project's GitHub page, found by its URL when not given. */
  openIssue(link: GithubLink, projectId?: string): void;
  /** Every session, for which issues are already in one. */
  sessions(): Session[];
  /** A session a start made but not its first chat, whose issues can be started again. */
  leftover(sessionId: string): boolean;
  /** Starts issues as the GitHub page's start bar does; resolves to the ones that did not start. */
  startIssues?(projectId: string, issues: GithubLink[], together: boolean): Promise<StartFailure[]>;
  /** What the start of the project's issues is at. */
  startStep?(projectId: string): string | undefined;
  /** Whether a start of the project's issues is under way, from anywhere. */
  startingIn(projectId: string): boolean;
  showSession(sessionId: string): void;
  /** Opens the dialog that deletes a session once the owner agrees. */
  askDelete?(sessionId: string): void;
};

export const DraftsContext: Context<DraftsEnv> = createContext<DraftsEnv>({
  repoOf: () => undefined,
  openIssue: (link) => openLink(link.url),
  sessions: () => [],
  leftover: () => false,
  startingIn: () => false,
  showSession: () => {},
});

export function useDraftsEnv(): DraftsEnv {
  return useContext(DraftsContext);
}
