import { type Context, createContext, useContext } from "solid-js";
import { openLink } from "../chat/links";
import type { GithubLink } from "../protocol/GithubLink";

export type DraftsEnv = {
  /** The project's repository as `owner/repo`, when it has a GitHub remote. */
  repoOf(projectId: string): string | undefined;
  /** Shows an issue or pull request; the app opens it on its GitHub page. */
  openIssue(link: GithubLink): void;
};

export const DraftsContext: Context<DraftsEnv> = createContext<DraftsEnv>({
  repoOf: () => undefined,
  openIssue: (link) => openLink(link.url),
});

export function useDraftsEnv(): DraftsEnv {
  return useContext(DraftsContext);
}
