import { type Context, createContext, useContext } from "solid-js";
import { openLink } from "../chat/links";
import type { GithubLink } from "../protocol/GithubLink";
import type { Session } from "../protocol/Session";
import type { StartFailure } from "../state/app";

export type DraftsEnv = {
  /** The project's repository as `owner/repo`, when it has a GitHub remote. */
  repoOf(projectId: string): string | undefined;
  /** Shows an issue or pull request; the app opens it on its GitHub page. */
  openIssue(link: GithubLink): void;
  /** Every session, for which issues are already in one. */
  sessions(): Session[];
  /** A session a start made but not its first chat, whose issues can be started again. */
  leftover(sessionId: string): boolean;
  /** Starts issues as the GitHub page's start bar does; resolves to the ones that did not start. */
  startIssues?(projectId: string, issues: GithubLink[], together: boolean): Promise<StartFailure[]>;
  showSession(sessionId: string): void;
};

export const DraftsContext: Context<DraftsEnv> = createContext<DraftsEnv>({
  repoOf: () => undefined,
  openIssue: (link) => openLink(link.url),
  sessions: () => [],
  leftover: () => false,
  showSession: () => {},
});

export function useDraftsEnv(): DraftsEnv {
  return useContext(DraftsContext);
}
