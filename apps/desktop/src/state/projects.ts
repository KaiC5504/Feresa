import { createSignal } from "solid-js";
import type { Project } from "../protocol/Project";

/** Windows paths compare without case, separator style or a trailing separator. */
export function pathKey(path: string): string {
  return path.replaceAll("/", "\\").replace(/\\+$/, "").toLowerCase();
}

export function createProjects() {
  const [list, set] = createSignal<Project[]>([]);
  return {
    list,
    set,
    upsert(project: Project) {
      set((all) =>
        all.some((p) => p.id === project.id) ? all.map((p) => (p.id === project.id ? project : p)) : [...all, project],
      );
    },
    drop(projectId: string) {
      set((all) => all.filter((p) => p.id !== projectId));
    },
    byPath(path: string) {
      const key = pathKey(path);
      return list().find((p) => pathKey(p.path) === key);
    },
  };
}
