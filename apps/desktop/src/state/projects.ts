import type { Project } from "../protocol/Project";
import { createList } from "./collections";

/** Windows paths compare without case, separator style or a trailing separator. */
export function pathKey(path: string): string {
  return path.replaceAll("/", "\\").replace(/\\+$/, "").toLowerCase();
}

/** The projects that are one, without the place of the chats that belong to none. */
export const withoutChats = (projects: readonly Project[]) => projects.filter((p) => p.chats !== true);

export function createProjects() {
  const projects = createList<Project>();
  return {
    ...projects,
    byPath(path: string) {
      const key = pathKey(path);
      return projects.list().find((p) => pathKey(p.path) === key);
    },
  };
}
