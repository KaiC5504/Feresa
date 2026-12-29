import { type Context, createContext, useContext } from "solid-js";
import type { ProjectProposal } from "../protocol/ProjectProposal";

export type NewProjectsEnv = {
  /** Lets the owner pick the folder a new project's own goes in; absent where no disk can be shown. */
  pickParent?(): Promise<string | undefined>;
  /** The chat's project is there, and its first message waits to be sent. */
  made(proposal: ProjectProposal): void;
  /** Whether the project is still in Feresa. */
  has(projectId: string): boolean;
  open(projectId: string): void;
};

export const NewProjectsContext: Context<NewProjectsEnv> = createContext<NewProjectsEnv>({
  made: () => {},
  has: () => false,
  open: () => {},
});

export const useNewProjects = (): NewProjectsEnv => useContext(NewProjectsContext);
